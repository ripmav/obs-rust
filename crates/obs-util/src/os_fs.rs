//! Platform file helpers (S-023 R61/R62, §5.5–5.6), used by
//! `config_save_safe` (S-007 R05) and the P1-07 recipe.
//!
//! - `os_file_exists` / `os_safe_replace` (R61/R62): cross-platform.
//! - P1-07.1 (R50/R51, R70–R73): `os_fopen`, `os_wfopen`, `os_mkdir`,
//!   `os_mkdirs`, `os_rename`, `os_unlink`, `os_copyfile` — cross-platform:
//!   unix per `platform.c`/`platform-nix.c`, Windows per
//!   `platform.c`/`platform-windows.c` (UTF-8→UTF-16 for every call; a
//!   leading UTF-8 BOM is stripped first — the C Windows `utf8_to_wchar`
//!   does, S-023-R23).
//!   C platform differences (pinned by the `wp30_windows` tests):
//!   Windows `os_rename` is `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` — a
//!   directory onto a FILE target succeeds (the file is replaced by the
//!   directory; nix `rename(2)` fails) and a directory onto an existing
//!   directory never replaces it (even when empty; nix replaces an empty
//!   dir); a lone surrogate in an `os_wfopen` name is accepted (NTFS
//!   allows unpaired surrogates in names — nix converts to the empty
//!   string → NULL). `os_copyfile` is C-parity on both platforms: an
//!   existing destination is REFUSED (Q-10 — nix checks
//!   `os_file_exists`, Windows `CopyFileW` with `bFailIfExists` TRUE).
//!   Beyond MAX_PATH (260 units): the un-converting calls
//!   (fopen/rename/copyfile/unlink) work via the `\\?\` prefix without
//!   per-process long-path awareness (neither the test process nor the
//!   pinned obs-studio manifest declares awareness); `os_mkdir(s)`
//!   converts backslash→slash per C and so cannot take a `\\?\` prefix —
//!   plain >260 paths need a long-path-aware host.
//!
//! Logging: the R76 `is_dir` debug line and the U4/U5 D-Bus/portal
//! lines (os_inhibit) go through an injectable sink (the dl.rs error
//! sink pattern — obs-util sits below the S-001 base logging layer;
//! the `obs-ffi` swap bridge routes it through the C `blog`).

use std::ffi::CStr;
use std::fs;
use std::os::raw::c_void;
use std::path::Path;
use std::sync::Mutex;

/// S-001 log levels (the C values); the sink receives these.
pub const LOG_ERROR: i32 = 100;
/// S-001 log level (the C value).
pub const LOG_WARNING: i32 = 200;
/// S-001 log level (the C value).
pub const LOG_DEBUG: i32 = 400;

type LogSink = dyn FnMut(i32, &str) + Send;

static PLATFORM_LOG_SINK: Mutex<Option<Box<LogSink>>> = Mutex::new(None);

/// Route platform-helper log lines (R76 `is_dir`, U4/U5 D-Bus/portal)
/// through `sink` instead of the default `eprintln!`.
pub fn set_platform_log_sink(sink: impl FnMut(i32, &str) + Send + 'static) {
    *PLATFORM_LOG_SINK.lock().unwrap() = Some(Box::new(sink));
}

/// Log a platform-helper line (the sink, or `eprintln!` with the C
/// default-handler prefix).
pub fn log_platform(level: i32, line: &str) {
    let mut guard = PLATFORM_LOG_SINK.lock().unwrap();
    if let Some(sink) = guard.as_mut() {
        sink(level, line);
    } else {
        eprintln!("{level}: {line}");
    }
}

/// S-023-R62 `os_file_exists(path)`: true iff the path can be accessed
/// (`access(path, F_OK)` — symbolic links are followed, so a dangling
/// link does not exist; directories count).
#[must_use]
pub fn os_file_exists(path: &Path) -> bool {
    fs::metadata(path).is_ok()
}

/// S-023-R70 `os_mkdir` result codes (the C `MKDIR_*` defines).
pub const MKDIR_SUCCESS: i32 = 0;
/// S-023-R70: the name already exists (`EEXIST`).
pub const MKDIR_EXISTS: i32 = 1;
/// S-023-R70: any other failure.
pub const MKDIR_ERROR: i32 = -1;

/// S-023-R50 `os_fopen(path, mode)`: unix — the C library `fopen` on the
/// raw path bytes. Windows — the path is converted UTF-8→UTF-16 (the C
/// reference: `os_utf8_to_wcs_ptr` + `os_wfopen`) and opened wide. `NULL`
/// in C is unrepresentable here (the bridge returns NULL for a NULL path
/// without calling).
pub fn os_fopen(path: &CStr, mode: &CStr) -> *mut c_void {
    #[cfg(unix)]
    {
        // SAFETY: `path`/`mode` are valid NUL-terminated C strings for the call; `fopen` returns a valid `FILE *` or NULL. The pointer cast keeps the value in the C `FILE *` shape for the caller.
        unsafe { libc::fopen(path.as_ptr(), mode.as_ptr()) as *mut c_void }
    }
    #[cfg(windows)]
    {
        // C (platform.c): os_utf8_to_wcs_ptr(path) -> os_wfopen(wpath, mode)
        let cps =
            crate::utf8::os_utf8_to_wcs_ptr(crate::utf8::strip_utf8_bom(path.to_bytes()), None);
        // the converter's trailing 0 is the `wide` contract's terminator
        os_wfopen(&cps[..cps.len() - 1], mode)
    }
}

/// S-023-R51 `os_wfopen(wpath, mode)`: unix — the wide path is converted
/// to UTF-8 exactly like the C reference (`os_wcs_to_utf8_ptr`) and opened
/// with `fopen`. Windows — the C reference (MSVC) converts the *mode*
/// UTF-8→UTF-16 and calls `_wfopen` on the wide path as is. A path that
/// fails conversion (a lone surrogate) yields the empty string, so
/// `fopen("")`/`_wfopen("")` fails and the result is NULL. `wide` is the
/// code points WITHOUT the terminating 0 (the bridge scans the C string).
pub fn os_wfopen(wide: &[u32], mode: &CStr) -> *mut c_void {
    #[cfg(unix)]
    {
        let bytes = crate::utf8::os_wcs_to_utf8_ptr(wide, None);
        // SAFETY: `bytes` is NUL-terminated (the converter's invariant) and alive for the call; `mode` is a valid C string. The pointer cast keeps the value in the C `FILE *` shape for the caller; `.cast()` targets `c_char` portably (i8 on x86_64, u8 on aarch64).
        unsafe { libc::fopen(bytes.as_ptr().cast(), mode.as_ptr()) as *mut c_void }
    }
    #[cfg(windows)]
    {
        // C (platform.c, MSVC): os_utf8_to_wcs_ptr(mode) -> _wfopen(wpath, wcs_mode)
        use crate::winapi;
        let mut wpath = to_wide(wide);
        wpath.push(0); // the `wide` contract excludes the terminating 0
        let wmode = to_wide(&crate::utf8::os_utf8_to_wcs_ptr(
            crate::utf8::strip_utf8_bom(mode.to_bytes()),
            None,
        ));
        // SAFETY: `wpath`/`wmode` are NUL-terminated UTF-16 strings for the call; `_wfopen` returns a valid `FILE *` or NULL (the opaque C FILE stays in the C shape for the caller).
        unsafe { winapi::_wfopen(wpath.as_ptr(), wmode.as_ptr()) }
    }
}

/// Code points (the converter's `u32` form) to UTF-16 code units (the
/// Windows `wchar_t`). Code points Unicode rejects (a lone surrogate from
/// a `wide` caller; a value > U+10FFFF from the decoder's 5/6-byte
/// sequences — R07 has no upper bound) keep their low 16 bits, as the
/// 2-byte `wchar_t` storage does — a lone surrogate then fails in the
/// WinAPI, as in C. The C Windows reference's own handling of 5/6-byte
/// input (`MultiByteToWideChar`, S-023-R23 "informative") is unverified
/// here (no MSVC host, no vector pins it — WP-30 bug audit S1(b)).
/// `pub`: the obs-ffi `abi_platform_c` `os_stat` reuses it (the
/// P1-07.4 bug-fix round — the bridge must not re-implement the narrowing
/// with a wrong rule); `pub(crate)` would not cross the crate boundary
/// (E0603 in obs-ffi).
#[cfg(windows)]
pub fn to_wide(cps: &[u32]) -> Vec<u16> {
    let mut out = Vec::with_capacity(cps.len() * 2);
    for &cp in cps {
        match char::from_u32(cp) {
            Some(ch) => {
                let mut buf = [0u16; 2];
                out.extend_from_slice(ch.encode_utf16(&mut buf));
            }
            None => out.push(cp as u16),
        }
    }
    out
}

/// C's `os_utf8_to_wcs_ptr` on a C path: NUL-terminated UTF-16 out
/// (terminator included). Invalid UTF-8 yields the empty string (the
/// converter's C-parity), so the WinAPI call fails like the reference.
/// A leading UTF-8 BOM is stripped first: the C Windows `utf8_to_wchar`
/// removes it (`has_utf8_bom`, utf8.c) while the shared S-023 nix
/// converter does not (S-023-R23 parity, WP-30 bug audit S1(a) —
/// closed by the WP-38 bug fix: the strip now lives in the shared
/// `crate::utf8::strip_utf8_bom` and covers every Windows
/// UTF-8→UTF-16 site).
#[cfg(windows)]
fn cstr_to_wide(c: &CStr) -> Vec<u16> {
    to_wide(&crate::utf8::os_utf8_to_wcs_ptr(
        crate::utf8::strip_utf8_bom(c.to_bytes()),
        None,
    ))
}

/// C's `os_utf8_to_wcs_ptr` on a `&Path` (the Windows `os_safe_replace`
/// takes paths where the C reference takes UTF-8 `const char *`):
/// NUL-terminated UTF-16 out. On Windows the `OsStr` representation is
/// WTF-8 (UTF-8-compatible), so `encode_wide` is the direct
/// platform-representation conversion — the same UTF-16 the C reference's
/// `os_utf8_to_wcs_ptr` produces for the same bytes (an unpaired surrogate
/// fails in the WinAPI here, as the C converter's empty result fails
/// there).
#[cfg(windows)]
fn path_to_wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// S-023-R70 `os_mkdir(path)`: unix — `mkdir(path, 0755)` (before umask).
/// Windows — `CreateDirectoryW` on the UTF-16 path (the C reference);
/// `ERROR_ALREADY_EXISTS` maps to `MKDIR_EXISTS` (a directory **and** a
/// file, unlike the nix `EEXIST` case list). `MKDIR_SUCCESS` if created,
/// `MKDIR_EXISTS` when the name already exists, `MKDIR_ERROR` otherwise
/// (missing parent, parent not a directory, empty path, …). Backslashes
/// are separators on Windows (ordinary name characters on unix).
pub fn os_mkdir(path: &CStr) -> i32 {
    #[cfg(unix)]
    {
        // SAFETY: `path` is a valid NUL-terminated C string for the call.
        if unsafe { libc::mkdir(path.as_ptr(), 0o755) } == 0 {
            return MKDIR_SUCCESS;
        }
        // SAFETY: `mkdir` was called on this thread immediately before.
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EEXIST) {
            MKDIR_EXISTS
        } else {
            MKDIR_ERROR
        }
    }
    #[cfg(windows)]
    {
        // C (platform-windows.c): os_utf8_to_wcs_ptr -> CreateDirectoryW
        use crate::winapi;
        let w = cstr_to_wide(path);
        // SAFETY: `w` is a NUL-terminated UTF-16 path for the call; NULL is the default security attributes.
        if unsafe { winapi::CreateDirectoryW(w.as_ptr(), std::ptr::null()) } != 0 {
            return MKDIR_SUCCESS;
        }
        // SAFETY: `CreateDirectoryW` failed on this thread immediately before.
        if unsafe { winapi::GetLastError() } == winapi::ERROR_ALREADY_EXISTS {
            MKDIR_EXISTS
        } else {
            MKDIR_ERROR
        }
    }
}

/// S-023-R71 `os_mkdirs(path)`: every `\\` is replaced by `/` in a copy,
/// then the C `recursive_mkdir` recursion: `os_mkdir(p)`; if the result
/// is not `MKDIR_ERROR` return it; else, without a `/` return
/// `MKDIR_ERROR`; else recurse on the parent up to the last `/` and, if
/// the recursion did not fail, retry `os_mkdir(p)`. The result describes
/// only the final component. `"."`, `".."` and `"./"` return
/// `MKDIR_EXISTS`; the empty string is `MKDIR_ERROR` (S-023 D-4: the
/// reference crashes, the port must not). The recursion is the
/// cross-platform C code of `platform.c` (only `os_mkdir` differs per OS).
pub fn os_mkdirs(dir: &CStr) -> i32 {
    let mut bytes: Vec<u8> = dir
        .to_bytes()
        .iter()
        .map(|&b| if b == b'\\' { b'/' } else { b })
        .collect();
    // The C recursion works on the NUL-terminated buffer, mutating the
    // last-slash position in place.
    bytes.push(0);
    recursive_mkdir(&mut bytes, os_mkdir)
}

/// The C `recursive_mkdir` recursion (platform.c); the mkdir call is a
/// parameter so the B1 regression test can run it under Miri with a stub
/// (Miri cannot run `mkdir`).
fn recursive_mkdir(path: &mut [u8], mkdir: fn(&CStr) -> i32) -> i32 {
    // SAFETY: `path` is NUL-terminated for the whole recursion (invariant of this function and its caller); `.cast()` targets `c_char` portably (i8 on x86_64, u8 on aarch64). The `CStr` is derived per call and dropped before the buffer is mutated again — the WP-30 bug audit B1: the old code held one `CStr` across the recursive buffer rewrite and read it back at the final `mkdir` (Stacked Borrows UB, Miri-reproducible).
    let ret = mkdir(unsafe { CStr::from_ptr(path.as_ptr().cast()) });
    if ret != MKDIR_ERROR {
        return ret;
    }
    // `strrchr(path, '/')` — the NUL terminator is the last buffer byte
    // (invariant), so the scan over the whole buffer is the scan over the
    // C string.
    match path.iter().rposition(|&b| b == b'/') {
        None => MKDIR_ERROR,
        Some(i) => {
            let saved = path[i];
            path[i] = 0;
            let ret = recursive_mkdir(path, mkdir);
            path[i] = saved;
            if ret == MKDIR_ERROR {
                return MKDIR_ERROR;
            }
            // SAFETY: the buffer is NUL-terminated again after the slash restore.
            mkdir(unsafe { CStr::from_ptr(path.as_ptr().cast()) })
        }
    }
}

/// S-023-R72 `os_rename(old, new)`: 0 or -1. unix — `rename(2)`: replaces
/// an existing file target; directory/file cross and non-empty-directory
/// targets fail (-1); renaming onto itself succeeds. Windows —
/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` (the C reference): same
/// observable rules, different call.
pub fn os_rename(old: &CStr, new: &CStr) -> i32 {
    #[cfg(unix)]
    {
        // SAFETY: both are valid NUL-terminated C strings for the call.
        if unsafe { libc::rename(old.as_ptr(), new.as_ptr()) } == 0 {
            0
        } else {
            -1
        }
    }
    #[cfg(windows)]
    {
        // C (platform-windows.c): os_utf8_to_wcs_ptr both -> MoveFileExW(MOVEFILE_REPLACE_EXISTING)
        use crate::winapi;
        let wold = cstr_to_wide(old);
        let wnew = cstr_to_wide(new);
        // SAFETY: both are NUL-terminated UTF-16 paths for the call.
        if unsafe {
            winapi::MoveFileExW(
                wold.as_ptr(),
                wnew.as_ptr(),
                winapi::MOVEFILE_REPLACE_EXISTING,
            )
        } != 0
        {
            0
        } else {
            -1
        }
    }
}

/// S-023-R72 `os_unlink(path)`: 0 or -1. unix — `unlink(2)` (files and
/// links, not directories). Windows — `DeleteFileW` (the C reference;
/// directories fail, as on unix).
pub fn os_unlink(path: &CStr) -> i32 {
    #[cfg(unix)]
    {
        // SAFETY: `path` is a valid NUL-terminated C string for the call.
        if unsafe { libc::unlink(path.as_ptr()) } == 0 {
            0
        } else {
            -1
        }
    }
    #[cfg(windows)]
    {
        // C (platform-windows.c): os_utf8_to_wcs_ptr -> DeleteFileW
        use crate::winapi;
        let w = cstr_to_wide(path);
        // SAFETY: `w` is a NUL-terminated UTF-16 path for the call.
        if unsafe { winapi::DeleteFileW(w.as_ptr()) } != 0 {
            0
        } else {
            -1
        }
    }
}

/// S-023-R73 `os_copyfile(in, out)`: 0 or -1. unix — the exact C call
/// sequence: if `out` exists (links followed) return -1 untouched; open
/// `in` binary (failure -> -1, `out` not created); open `out` `ab+`
/// (failure -> -1, `in` closed); copy 4096-byte blocks (`fread`; write
/// what was read; loop while the block was full); 0 iff `feof(in)` else
/// -1. A directory as `in` returns -1 after creating an empty `out`
/// (Q-10 — `fopen(dir, "rb")` succeeds, the first `fread` fails). The new
/// file is `0666 & ~umask` (not copied from the source). Windows —
/// `CopyFileW(in, out, TRUE)` (the C reference): `bFailIfExists` TRUE —
/// an existing destination is REFUSED (`ERROR_FILE_EXISTS`; C parity with
/// the nix Q-10 refuse, no platform difference), a directory `in` fails
/// with no destination created.
pub fn os_copyfile(in_path: &CStr, out_path: &CStr) -> i32 {
    #[cfg(unix)]
    {
        // The reference refuses when the DESTINATION already exists (Q-10).
        let out_bytes = out_path.to_bytes().to_vec();
        let out_os = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&out_bytes);
        if os_file_exists(std::path::Path::new(out_os)) {
            return -1;
        }
        // SAFETY: valid NUL-terminated paths and mode strings for the call; `fopen` returns a valid `FILE *` or NULL.
        let (file_in, file_out) = unsafe {
            let file_in = libc::fopen(in_path.as_ptr(), c"rb".as_ptr());
            if file_in.is_null() {
                return -1;
            }
            let file_out = libc::fopen(out_path.as_ptr(), c"ab+".as_ptr());
            (file_in, file_out)
        };
        if file_out.is_null() {
            // The C `error:` label: close what is open, return -1.
            // SAFETY: `file_in` is a live `FILE *` (created above).
            unsafe { libc::fclose(file_in) };
            return -1;
        }
        let mut data = [0u8; 4096];
        let mut size: usize;
        loop {
            // SAFETY: `file_in` is a live `FILE *`; `data` is a 4096-byte buffer.
            size = unsafe { libc::fread(data.as_mut_ptr().cast(), 1, data.len(), file_in) };
            if size != 0 {
                // SAFETY: `data` is valid for `size` bytes (just read).
                size = unsafe { libc::fwrite(data.as_ptr().cast(), 1, size, file_out) };
            }
            if size != data.len() {
                break;
            }
        }
        // SAFETY: `file_in` is a live `FILE *` for the call.
        let ret = if unsafe { libc::feof(file_in) } != 0 {
            0
        } else {
            -1
        };
        // SAFETY: both are live `FILE *` (created above, closed once).
        unsafe {
            libc::fclose(file_out);
            libc::fclose(file_in);
        }
        ret
    }
    #[cfg(windows)]
    {
        // C (platform-windows.c): os_utf8_to_wcs_ptr both -> CopyFileW(in, out, TRUE)
        use crate::winapi;
        let win = cstr_to_wide(in_path);
        let wout = cstr_to_wide(out_path);
        // bFailIfExists = TRUE: an existing destination is REFUSED
        // (ERROR_FILE_EXISTS — C parity with the nix Q-10 refuse)
        // SAFETY: both are NUL-terminated UTF-16 paths for the call.
        if unsafe { winapi::CopyFileW(win.as_ptr(), wout.as_ptr(), 1) } != 0 {
            0
        } else {
            -1
        }
    }
}

/// S-023-R61 `os_safe_replace(target, from, backup)`. **Unix** (the POSIX
/// chain): if `backup` is given and `target` exists (`os_file_exists`),
/// rename target -> backup (failure -> -1); then rename from -> target
/// (0 or -1). **No rollback**: when the second rename fails, the target
/// has already been moved to the backup (Q-9). An empty backup path is
/// used as a path (the rename fails -> -1 if the target exists).
/// `rename` replaces an existing file target atomically.
/// **Windows** (the C reference, platform-windows.c:751 — S-023 §Windows:
/// "rename replace semantics and `os_safe_replace` use
/// `MoveFileEx`/`ReplaceFile`"): `ReplaceFileW` is the primary path (the
/// backup is handled natively — NOT a separate target->backup rename);
/// on `ERROR_FILE_NOT_FOUND` (the target does not exist) it falls back to
/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`. The post-failure backup/
/// target state is `ReplaceFileW`-internal — the C reference does not pin
/// it either (its fallback only special-cases `ERROR_FILE_NOT_FOUND`), so
/// the Q-9 no-rollback quirk is a POSIX-only contract here.
pub fn os_safe_replace(target: &Path, from: &Path, backup: Option<&Path>) -> i32 {
    #[cfg(unix)]
    {
        if let Some(backup) = backup
            && os_file_exists(target)
            && fs::rename(target, backup).is_err()
        {
            return -1;
        }
        match fs::rename(from, target) {
            Ok(()) => 0,
            Err(_) => -1,
        }
    }
    #[cfg(windows)]
    {
        // C (platform-windows.c:751): ReplaceFileW(wtarget, wfrom,
        // wbackup, 0, NULL, NULL) primary; MoveFileExW(wfrom, wtarget,
        // MOVEFILE_REPLACE_EXISTING) on ERROR_FILE_NOT_FOUND.
        use crate::winapi;
        let wtarget = path_to_wide(target);
        let wfrom = path_to_wide(from);
        let wbackup = backup.map(path_to_wide);
        // SAFETY: all three are NUL-terminated UTF-16 paths for the call;
        // the two reserved arguments are NULL (the C reference passes
        // NULL, NULL).
        if unsafe {
            winapi::ReplaceFileW(
                wtarget.as_ptr(),
                wfrom.as_ptr(),
                wbackup.as_ref().map_or(std::ptr::null(), |b| b.as_ptr()),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } != 0
        {
            return 0;
        }
        // SAFETY: `ReplaceFileW` failed on this thread immediately before.
        if unsafe { winapi::GetLastError() } == winapi::ERROR_FILE_NOT_FOUND {
            // SAFETY: both are NUL-terminated UTF-16 paths for the call.
            if unsafe {
                winapi::MoveFileExW(
                    wfrom.as_ptr(),
                    wtarget.as_ptr(),
                    winapi::MOVEFILE_REPLACE_EXISTING,
                )
            } != 0
            {
                0
            } else {
                -1
            }
        } else {
            -1
        }
    }
}

// ---------------------------------------------------------------------------
// P1-07.4 (platform.c FILE* tier): S-023 R52–R60 — the whole-file read/write
// family. The C reference routes everything through the C platform file API
// (`os_fopen` + the stdio calls); the port keeps that contract (the P1-25.6
// f3dcaa6 lesson: the bridge must route file I/O the way the C does). The
// C allocator tier (`bmalloc` results the callers `bfree`) is the bridge's
// job — the crate side returns owned `Vec`s.
// ---------------------------------------------------------------------------

/// C `os_ftelli64(FILE *)` (platform.c): unix `ftello`, Windows `_ftelli64`
/// (the C reference's `_MSC_VER` branch). The `FILE *` stays opaque
/// (`c_void`) — the C shape for the caller.
pub fn os_ftelli64(file: *mut c_void) -> i64 {
    #[cfg(unix)]
    {
        // SAFETY: `file` is a live C `FILE *` (the platform API's contract);
        // `ftello` reads its position.
        unsafe { libc::ftello(file.cast::<libc::FILE>()) as i64 }
    }
    #[cfg(windows)]
    {
        use crate::winapi;
        // SAFETY: `file` is a live C `FILE *`; `_ftelli64` reads its position.
        unsafe { winapi::_ftelli64(file) }
    }
}

/// C `os_fseeki64(FILE *, int64_t, int)` (platform.c): unix `fseeko`,
/// Windows `_fseeki64`. `0`/`-1` as in C.
pub fn os_fseeki64(file: *mut c_void, offset: i64, origin: i32) -> i32 {
    #[cfg(unix)]
    {
        // SAFETY: `file` is a live C `FILE *`; `fseeko` moves its position.
        unsafe { libc::fseeko(file.cast::<libc::FILE>(), offset as libc::off_t, origin) }
    }
    #[cfg(windows)]
    {
        use crate::winapi;
        // SAFETY: `file` is a live C `FILE *`; `_fseeki64` moves its position.
        unsafe { winapi::_fseeki64(file, offset, origin) }
    }
}

/// C `os_fgetsize(FILE *)` (S-023 R53): the size of the open file (the
/// position of the handle is restored). `fseek(END) == -1` -> -1; the
/// `ftelli64` error is returned as -1. The C's errno-preservation side
/// effect on the restore path is not reproduced (no contract consumer
/// reads it — the conformance runner does not; documented).
pub fn os_fgetsize(file: *mut c_void) -> i64 {
    let cur = os_ftelli64(file);
    // SAFETY-forwarded contract: `file` is a live C `FILE *`.
    if os_fseeki64(file, 0, libc::SEEK_END) == -1 {
        return -1;
    }
    let size = os_ftelli64(file);
    // C: the restore's own failure only overwrites errno when the size
    // read failed; neither outcome changes the return value.
    let _ = os_fseeki64(file, cur, libc::SEEK_SET);
    size
}

/// One `fread` of `buf.len()` bytes (size 1) from the open `FILE *` — the
/// raw read the C reference's unchecked `fread`s make (the return values
/// of the seek/BOM reads are ignored there; the port keeps the same shape
/// and the callers below discard the results like C).
fn fread_raw(file: *mut c_void, buf: &mut [u8]) -> usize {
    // SAFETY: `file` is a live C `FILE *`; `buf` is valid storage; `fread`
    // writes at most `buf.len()` bytes.
    unsafe {
        libc::fread(
            buf.as_mut_ptr().cast::<c_void>(),
            1,
            buf.len(),
            file.cast::<libc::FILE>(),
        )
    }
}

/// One `fwrite` of `buf` as a single item (the C `fwrite(str, len, 1, f)`
/// shape): `1` on success, `0` on failure.
fn fwrite_raw(file: *mut c_void, buf: &[u8]) -> usize {
    // SAFETY: `file` is a live C `FILE *`; `buf` is alive for the call.
    unsafe {
        libc::fwrite(
            buf.as_ptr().cast::<c_void>(),
            buf.len(),
            1,
            file.cast::<libc::FILE>(),
        )
    }
}

/// C `fclose(FILE *)` (the P1-07.4 family closes every handle it opens).
pub fn os_fclose(file: *mut c_void) {
    #[cfg(unix)]
    {
        // SAFETY: `file` is a live C `FILE *` from `os_fopen`.
        unsafe { libc::fclose(file.cast::<libc::FILE>()) };
    }
    #[cfg(windows)]
    {
        use crate::winapi;
        // SAFETY: `file` is a live C `FILE *` from `os_fopen`.
        unsafe { winapi::fclose(file) };
    }
}

/// C `os_fread_utf8(FILE *, char **pstr)` (S-023 R55, D-3): the whole
/// file as raw bytes with one leading UTF-8 BOM removed; `None` when the
/// file is empty or the read is short (C: `*pstr` stays NULL).
/// **D-3 (documented defect, kept):** the C reference always returns 0
/// (the length is never assigned — S-023 D-3); the bridge reproduces the
/// 0, this port reports the bytes only.
pub fn os_fread_utf8(file: *mut c_void) -> Option<Vec<u8>> {
    // C: the two fseeks and the BOM fread are unchecked (quirk — kept).
    let _ = os_fseeki64(file, 0, libc::SEEK_END);
    let size = os_ftelli64(file) as usize;
    if size == 0 {
        return None;
    }
    let mut bom = [0u8; 3];
    let _ = os_fseeki64(file, 0, libc::SEEK_SET);
    let _ = fread_raw(file, &mut bom);
    let offset = if bom == [0xEF, 0xBB, 0xBF] { 3 } else { 0 };
    // C: `size -= offset` in size_t (wrapping).
    let size = size.wrapping_sub(offset);
    if size == 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    let _ = os_fseeki64(file, offset as i64, libc::SEEK_SET);
    let n = fread_raw(file, &mut buf);
    if n == 0 {
        return None;
    }
    buf.truncate(n);
    Some(buf)
}

/// C `os_fread_mbs(FILE *, char **pstr)` (S-023 R56): the whole file read
/// as raw bytes, NUL-terminated, converted through the multibyte → wide →
/// UTF-8 chain (`os_mbs_to_utf8_ptr` — `len` ignored, Q-14: a `00` inside
/// the file ends the converted text); `None` when the file is empty or
/// the read is short (C: `*pstr` stays NULL, 0).
pub fn os_fread_mbs(file: *mut c_void) -> Option<Vec<u8>> {
    // C: the fseeks are unchecked (quirk — kept).
    let _ = os_fseeki64(file, 0, libc::SEEK_END);
    let size = os_ftelli64(file) as usize;
    if size == 0 {
        return None;
    }
    let mut raw = vec![0u8; size];
    let _ = os_fseeki64(file, 0, libc::SEEK_SET);
    let n = fread_raw(file, &mut raw);
    if n == 0 {
        return None;
    }
    raw.truncate(n);
    // C: `mbstr[size] = 0` — the C string the conversion runs over.
    raw.push(0);
    Some(crate::utf8::os_mbs_to_utf8_ptr(&raw, Some(n)))
}

/// C `os_get_file_size(const char *path)` (S-023 R59): the size of the
/// file (opened `rb`); -1 when it cannot be opened.
pub fn os_get_file_size(path: &CStr) -> i64 {
    let f = os_fopen(path, c"rb");
    if f.is_null() {
        return -1;
    }
    let sz = os_fgetsize(f);
    os_fclose(f);
    sz
}

/// C `os_quick_read_utf8_file(const char *path)` (S-023 R57): the whole
/// file as raw UTF-8 bytes (one leading BOM stripped); `None` when the
/// file cannot be opened, is empty or BOM-only (the C `*pstr` NULL case —
/// the bridge returns NULL to the caller).
pub fn os_quick_read_utf8_file(path: &CStr) -> Option<Vec<u8>> {
    let f = os_fopen(path, c"rb");
    if f.is_null() {
        return None;
    }
    let r = os_fread_utf8(f);
    os_fclose(f);
    r
}

/// C `os_quick_read_mbs_file(const char *path)` (S-023 R57): the multibyte
/// mirror of [`os_quick_read_utf8_file`] (the conversion per R56/Q-14).
pub fn os_quick_read_mbs_file(path: &CStr) -> Option<Vec<u8>> {
    let f = os_fopen(path, c"rb");
    if f.is_null() {
        return None;
    }
    let r = os_fread_mbs(f);
    os_fclose(f);
    r
}

/// C `os_quick_write_utf8_file(path, str, len, marker)` (S-023 R58):
/// create/truncate; `marker` prepends the UTF-8 BOM; the payload is
/// written as one item. The final flush/close results are not checked
/// (S-023 Q-13 — the C reference ignores them). `true` when the open and
/// every write succeeded.
pub fn os_quick_write_utf8_file(path: &CStr, data: &[u8], marker: bool) -> bool {
    let f = os_fopen(path, c"wb");
    if f.is_null() {
        return false;
    }
    if marker && fwrite_raw(f, &[0xEF, 0xBB, 0xBF]) != 1 {
        os_fclose(f);
        return false;
    }
    if !data.is_empty() && fwrite_raw(f, data) != 1 {
        os_fclose(f);
        return false;
    }
    // SAFETY: `f` is a live C `FILE *`; the flush/close results are ignored (Q-13).
    unsafe { libc::fflush(f.cast::<libc::FILE>()) };
    os_fclose(f);
    true
}

/// C `os_quick_write_mbs_file(path, str, len)` (S-023 R58): the UTF-8
/// input is converted multibyte-first (`os_utf8_to_mbs_ptr`) and written
/// as `mbs_len` items of one byte (the C `fwrite(mbs, 1, mbs_len, f)`
/// shape — different from the UTF-8 variant's single item). `true` when
/// the open succeeded (the C reference returns `true` even for an empty
/// conversion — Q-13 class).
pub fn os_quick_write_mbs_file(path: &CStr, data: &[u8]) -> bool {
    let f = os_fopen(path, c"wb");
    if f.is_null() {
        return false;
    }
    let mbs = crate::utf8::os_utf8_to_mbs_ptr(data, None);
    // The Vec carries the NUL terminator; the C `mbs_len` (the written
    // length) does not — the empty conversion writes nothing (P1-07.4
    // swap gate, vector 15).
    let mbs_len = mbs.len().saturating_sub(1);
    if mbs_len > 0 {
        // SAFETY: `f` is a live C `FILE *`; `mbs` is alive for the call; the
        // write result is ignored (the C reference ignores it too).
        unsafe {
            libc::fwrite(
                mbs.as_ptr().cast::<c_void>(),
                1,
                mbs_len,
                f.cast::<libc::FILE>(),
            )
        };
    }
    // SAFETY: `f` is a live C `FILE *`; the flush/close results are ignored (Q-13).
    unsafe { libc::fflush(f.cast::<libc::FILE>()) };
    os_fclose(f);
    true
}

/// The platform log sink is process-global: every test that installs
/// or asserts on it serialises on this lock (house pattern W9, like
/// `DL_TEST_LOCK` in dl.rs).
#[cfg(all(test, unix))]
pub(crate) static PLATFORM_SINK_TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(label: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("obs_rust_os_fs_{label}"));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    fn c(s: &str) -> std::ffi::CString {
        std::ffi::CString::new(s).unwrap()
    }

    #[cfg(windows)]
    fn wc(p: &Path) -> std::ffi::CString {
        std::ffi::CString::new(p.to_str().unwrap()).unwrap()
    }

    #[test]
    #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
    fn file_exists() {
        let d = dir("exists");
        assert!(!os_file_exists(&d.join("nope")));
        fs::write(d.join("f"), "x").unwrap();
        assert!(os_file_exists(&d.join("f")));
        assert!(os_file_exists(&d), "directories count");
        // a dangling link does not exist (the link is followed)
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.join("nope"), d.join("link")).unwrap();
            assert!(!os_file_exists(&d.join("link")));
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
    fn safe_replace_basic() {
        let d = dir("basic");
        let target = d.join("t.ini");
        let from = d.join("t.ini.tmp");
        let backup = d.join("t.ini.bak");
        fs::write(&target, "old").unwrap();
        fs::write(&from, "new").unwrap();
        // target exists -> it is moved to the backup, temp becomes target
        assert_eq!(os_safe_replace(&target, &from, Some(&backup)), 0);
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(fs::read_to_string(&backup).unwrap(), "old");
        assert!(!os_file_exists(&from), "the temp file no longer exists");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
    fn safe_replace_no_existing_target() {
        let d = dir("new");
        let target = d.join("t.ini");
        let from = d.join("t.ini.tmp");
        let backup = d.join("t.ini.bak");
        fs::write(&from, "new").unwrap();
        // no target -> no backup rename at all
        assert_eq!(os_safe_replace(&target, &from, Some(&backup)), 0);
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        assert!(!os_file_exists(&backup));
        // without a backup argument the same holds
        let from2 = d.join("t2.tmp");
        let target2 = d.join("t2");
        fs::write(&from2, "x").unwrap();
        assert_eq!(os_safe_replace(&target2, &from2, None), 0);
        assert_eq!(fs::read_to_string(&target2).unwrap(), "x");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
    fn safe_replace_q9_no_rollback() {
        // Q-9: when the second rename fails, the target has already
        // been moved to the backup (no rollback). Make the source
        // missing so the second rename must fail.
        let d = dir("q9");
        let target = d.join("t");
        let from = d.join("f");
        let backup = d.join("b");
        fs::write(&target, "old").unwrap();
        assert_eq!(os_safe_replace(&target, &from, Some(&backup)), -1);
        // The backup/target state after the failure is platform-specific:
        // on unix (the POSIX chain) the target was already moved to the
        // backup (Q-9, no rollback); on Windows the C reference routes
        // through ReplaceFileW (platform-windows.c:751) and the
        // post-failure state is ReplaceFileW-internal — the C reference
        // does not pin it either (its fallback only special-cases
        // ERROR_FILE_NOT_FOUND). Only the -1 return is portable.
        #[cfg(unix)]
        {
            assert_eq!(
                fs::read_to_string(&backup).unwrap(),
                "old",
                "target was already moved to backup"
            );
            assert!(!os_file_exists(&target));
        }
        assert!(!os_file_exists(&from));
        fs::remove_dir_all(&d).unwrap();
    }

    // -- the Windows safe-write chain (P1-07.4 CI fix round 5): a file
    // written through the C API family (os_fopen/_wfopen + fwrite +
    // fclose) blocked fs::rename/MoveFileExW as both rename source AND
    // target, while std::fs-written files did not — the two windows-latest
    // CI failures (abi_data::json_parse_and_file_roundtrip,
    // abi_platform_c::quick_write_safe_logs_and_replaces). The C Windows
    // reference routes os_safe_replace through ReplaceFileW
    // (platform-windows.c:751), not the nix rename chain — this pins that
    // chain end to end. The windows-latest CI job is the verifier (the
    // test is inert on Linux).
    #[cfg(windows)]
    #[test]
    #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
    fn safe_replace_c_api_written_files_windows() {
        let d = dir("capi_replace");
        // (1) the C-API-written file is the rename SOURCE onto a fresh
        // target (failure-2's shape: os_quick_write_utf8_file_safe's
        // temp write + replace).
        let from = d.join("a.tmp");
        let target = d.join("a");
        assert!(os_quick_write_utf8_file(&wc(&from), b"new", false));
        assert_eq!(os_safe_replace(&target, &from, None), 0);
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        // (2) the C-API-written file is the rename TARGET (failure-1's
        // shape: obs_data_save_json wrote x.json through the C API, then
        // obs_data_save_json_safe replaces it).
        let target2 = d.join("b");
        let from2 = d.join("b.tmp");
        assert!(os_quick_write_utf8_file(&wc(&target2), b"old", false));
        fs::write(&from2, b"new2").unwrap();
        assert_eq!(os_safe_replace(&target2, &from2, None), 0);
        assert_eq!(fs::read_to_string(&target2).unwrap(), "new2");
        fs::remove_dir_all(&d).unwrap();
    }

    // Diagnostic (P1-07.4 CI fix round 5): bypass os_safe_replace and
    // exercise the raw operation that failed in CI — fs::rename of a
    // C-API-written file. On failure the panic names the mechanism via
    // the raw OS error: 32 (ERROR_SHARING_VIOLATION) / 5
    // (ERROR_ACCESS_DENIED) would mean the C API close path leaks a
    // handle (dig into _wfopen/fclose/fflush and the C reference's exact
    // close sequence); any other code is a new lead. Kept in alongside
    // the regression test above (cheap — it pins the raw behavior and
    // reveals the mechanism if the os_safe_replace fix is wrong).
    #[cfg(windows)]
    #[test]
    #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
    fn rename_c_api_written_file_reveals_mechanism_windows() {
        let d = dir("capi_rename_diag");
        // the source shape: a C-API-written source renamed onto a fresh
        // target.
        let from = d.join("src.tmp");
        let target = d.join("dst");
        assert!(os_quick_write_utf8_file(&wc(&from), b"x", false));
        if let Err(e) = fs::rename(&from, &target) {
            panic!(
                "fs::rename of a C-API-written source failed: raw_os_error={:?} ({e})",
                e.raw_os_error()
            );
        }
        // the target shape: a C-API-written target renamed over by a
        // std::fs-written source.
        let target2 = d.join("dst2");
        let from2 = d.join("src2.tmp");
        assert!(os_quick_write_utf8_file(&wc(&target2), b"old", false));
        fs::write(&from2, b"new").unwrap();
        if let Err(e) = fs::rename(&from2, &target2) {
            panic!(
                "fs::rename over a C-API-written target failed: raw_os_error={:?} ({e})",
                e.raw_os_error()
            );
        }
        fs::remove_dir_all(&d).unwrap();
    }

    /// WP-30 bug audit B1 (Miri-runnable — no FS access): `recursive_mkdir`
    /// must not hold a `CStr` across the recursive buffer mutation (the old
    /// code read the first-call `CStr` back at the final `mkdir`, after the
    /// recursion had rewritten the buffer — Stacked Borrows UB that Miri
    /// reports on this exact sequence). The stubbed `mkdir` (Miri cannot
    /// run `mkdir`) fails only a final component `c`, so `"a/b/c"` runs
    /// mkdir(a/b/c) -> -1, mkdir(a/b) -> 0, retry mkdir(a/b/c) -> -1 — the
    /// final retry is the old stale-`CStr` read.
    #[test]
    fn mkdirs_recursion_retries_final_path() {
        static STUB_CALLS: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
        fn stub_mkdir(c: &CStr) -> i32 {
            STUB_CALLS.lock().unwrap().push(c.to_bytes().to_vec());
            if c.to_bytes().ends_with(b"c") {
                MKDIR_ERROR
            } else {
                MKDIR_SUCCESS
            }
        }
        let mut path = b"a/b/c".to_vec();
        path.push(0);
        assert_eq!(
            recursive_mkdir(&mut path, stub_mkdir),
            MKDIR_ERROR,
            "the result describes the final component"
        );
        assert_eq!(
            *STUB_CALLS.lock().unwrap(),
            vec![b"a/b/c".to_vec(), b"a/b".to_vec(), b"a/b/c".to_vec()],
            "the C recursion: truncate, recurse, restore, retry"
        );
        assert_eq!(path, b"a/b/c\0".to_vec(), "the buffer is restored");
    }

    #[cfg(unix)]
    mod wp30 {
        use super::*;

        /// P1-07.1: `os_fopen` (R50) — raw-byte `fopen`; missing file
        /// with `r` -> NULL; `wb` creates; a directory cannot be opened
        /// for writing (vectors 11-fopen-modes).
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn fopen_modes() {
            let d = dir("fopen");
            let missing = d.join("missing.txt");
            assert!(
                os_fopen(&c(missing.to_str().unwrap()), &c("rb")).is_null(),
                "missing file with rb -> NULL"
            );
            let target = d.join("one.txt");
            let f = os_fopen(&c(target.to_str().unwrap()), &c("wb"));
            assert!(!f.is_null(), "wb creates");
            // SAFETY: `f` is a live `FILE *` (created above).
            unsafe { libc::fclose(f as *mut _) };
            assert!(target.exists());
            // a directory cannot be opened for writing
            assert!(os_fopen(&c(d.to_str().unwrap()), &c("wb")).is_null());
            // a missing parent component fails
            let f = os_fopen(&c(d.join("nodir/x.txt").to_str().unwrap()), &c("wb"));
            assert!(f.is_null());
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1: `os_wfopen` (R51) — wide->UTF-8 conversion first;
        /// a lone surrogate converts to the empty string -> NULL
        /// (vector 11: `wfopen_cp 77,d800,2e,74,78,74` / `77,d800`).
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn wfopen_converts() {
            let d = dir("wfopen");
            // the full path, as UTF-16 code units (no terminating 0)
            let wide: Vec<u32> = d
                .join("w\u{e9}.txt")
                .to_str()
                .unwrap()
                .encode_utf16()
                .map(u32::from)
                .collect();
            let f = super::os_wfopen(&wide, &c("wb"));
            assert!(!f.is_null());
            // SAFETY: `f` is a live `FILE *` (created above).
            unsafe { libc::fclose(f as *mut _) };
            // "w\u{e9}.txt" was created
            assert!(d.join("w\u{e9}.txt").exists());
            // surrogate -> empty string -> fopen("") fails
            let f = super::os_wfopen(&[0x77, 0xd800, 0x2e, 0x74, 0x78, 0x74], &c("rb"));
            assert!(f.is_null());
            let f = super::os_wfopen(&[0x77, 0xd800], &c("wb"));
            assert!(f.is_null());
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1: `os_mkdir` (R70) — 0/1/-1 mapping incl. dangling
        /// links (vector 18-mkdir).
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn mkdir_results() {
            let d = dir("mkdir");
            assert_eq!(os_mkdir(&c(d.join("a").to_str().unwrap())), MKDIR_SUCCESS);
            assert_eq!(os_mkdir(&c(d.join("a").to_str().unwrap())), MKDIR_EXISTS);
            std::fs::write(d.join("file.txt"), "x").unwrap();
            assert_eq!(
                os_mkdir(&c(d.join("file.txt").to_str().unwrap())),
                MKDIR_EXISTS
            );
            assert_eq!(
                os_mkdir(&c(d.join("missing/child").to_str().unwrap())),
                MKDIR_ERROR
            );
            assert_eq!(
                os_mkdir(&c(d.join("file.txt/child").to_str().unwrap())),
                MKDIR_ERROR
            );
            // trailing slash is accepted; a backslash is an ordinary character
            assert_eq!(
                os_mkdir(&c(d.join("a/b/").to_str().unwrap())),
                MKDIR_SUCCESS
            );
            assert_eq!(
                os_mkdir(&c(d.join("back\\slash").to_str().unwrap())),
                MKDIR_SUCCESS
            );
            assert!(d.join("back\\slash").is_dir());
            // the empty path fails (not EEXIST)
            assert_eq!(os_mkdir(&c("")), MKDIR_ERROR);
            // `..` and `.` forms
            assert_eq!(
                os_mkdir(&c(d.join("a/../c").to_str().unwrap())),
                MKDIR_SUCCESS
            );
            assert_eq!(os_mkdir(&c(d.join("./d").to_str().unwrap())), MKDIR_SUCCESS);
            assert_eq!(os_mkdir(&c(d.join("./d").to_str().unwrap())), MKDIR_EXISTS);
            // links: to an existing dir and dangling both are EEXIST
            #[cfg(unix)]
            {
                // SAFETY: test — valid paths for `symlink`.
                unsafe {
                    let t = c(d.join("a").to_str().unwrap());
                    let l = c(d.join("lnk").to_str().unwrap());
                    libc::symlink(t.as_ptr(), l.as_ptr());
                }
                assert_eq!(os_mkdir(&c(d.join("lnk").to_str().unwrap())), MKDIR_EXISTS);
            }
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1: `os_mkdirs` (R71) — backslash conversion, recursion,
        /// final-component-only result, D-4 empty path (vector 19-mkdirs).
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn mkdirs() {
            let d = dir("mkdirs");
            let p = |s: &str| c(d.join(s).to_str().unwrap());
            assert_eq!(os_mkdirs(&p("x")), MKDIR_SUCCESS);
            assert_eq!(os_mkdirs(&p("x")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&p("p/q/r/s")), MKDIR_SUCCESS);
            assert!(d.join("p/q/r/s").is_dir());
            assert_eq!(os_mkdirs(&p("p/q/r/s")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&p("u/v/")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&p("w//x///y")), MKDIR_SUCCESS);
            assert_eq!(os_mkdirs(&p("./z/./k")), MKDIR_SUCCESS);
            // backslashes are separators here (unlike os_mkdir)
            assert_eq!(os_mkdirs(&p(r"b1\b2\b3")), MKDIR_SUCCESS);
            assert!(d.join("b1/b2/b3").is_dir());
            assert_eq!(os_mkdirs(&p(r"m1/m2\m3")), MKDIR_SUCCESS);
            // a regular file in the way: itself -> exists, under it -> -1
            std::fs::write(d.join("f.txt"), "x").unwrap();
            assert_eq!(os_mkdirs(&p("f.txt")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&p("f.txt/sub")), MKDIR_ERROR);
            assert_eq!(os_mkdirs(&p("f.txt/sub/deeper")), MKDIR_ERROR);
            assert!(!d.join("f.txt/sub").exists());
            // `.`/`..`/`./` -> 1
            assert_eq!(os_mkdirs(&c(".")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&c("..")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&c("./")), MKDIR_EXISTS);
            // D-4: the empty path must not crash (vector 37)
            assert_eq!(os_mkdirs(&c("")), MKDIR_ERROR);
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1: `os_rename` (R72) — POSIX rename semantics
        /// (vector 20-rename-unlink-rmdir).
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn rename() {
            let d = dir("rename");
            let p = |s: &str| c(d.join(s).to_str().unwrap());
            std::fs::write(d.join("a.txt"), "A").unwrap();
            assert_eq!(os_rename(&p("a.txt"), &p("c.txt")), 0);
            assert_eq!(std::fs::read_to_string(d.join("c.txt")).unwrap(), "A");
            assert!(!d.join("a.txt").exists());
            std::fs::write(d.join("b.txt"), "B").unwrap();
            // replaces an existing file target
            assert_eq!(os_rename(&p("c.txt"), &p("b.txt")), 0);
            assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "A");
            assert_eq!(os_rename(&p("missing.txt"), &p("x.txt")), -1);
            assert_eq!(os_rename(&p("b.txt"), &p("nodir/b.txt")), -1);
            // directories: onto empty dir replaces, onto non-empty fails,
            // file onto dir fails
            std::fs::create_dir(d.join("d1")).unwrap();
            std::fs::create_dir(d.join("d2")).unwrap();
            std::fs::write(d.join("d1/in"), "X").unwrap();
            assert_eq!(os_rename(&p("d1"), &p("d3")), 0);
            assert_eq!(os_rename(&p("d3"), &p("b.txt")), -1, "dir onto file");
            assert_eq!(os_rename(&p("b.txt"), &p("d2")), -1, "file onto dir");
            std::fs::write(d.join("d2/x"), "x").unwrap();
            assert_eq!(os_rename(&p("d3"), &p("d2")), -1, "dir onto non-empty dir");
            // onto an empty directory replaces it
            std::fs::create_dir(d.join("e1")).unwrap();
            std::fs::remove_file(d.join("d2/x")).unwrap();
            std::fs::remove_dir(d.join("d2")).unwrap();
            assert_eq!(os_rename(&p("e1"), &p("d2")), 0);
            // renaming onto itself succeeds
            assert_eq!(os_rename(&p("b.txt"), &p("b.txt")), 0);
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1: `os_unlink` (R72) — files and links, not directories
        /// (vector 20).
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn unlink() {
            let d = dir("unlink");
            let p = |s: &str| c(d.join(s).to_str().unwrap());
            std::fs::write(d.join("s.txt"), "S").unwrap();
            assert_eq!(os_unlink(&p("s.txt")), 0);
            assert_eq!(os_unlink(&p("s.txt")), -1);
            std::fs::create_dir(d.join("ud")).unwrap();
            assert_eq!(os_unlink(&p("ud")), -1, "unlink of a directory fails");
            // SAFETY: test — valid paths for `symlink`.
            unsafe {
                let t = c(d.join("ud").to_str().unwrap());
                let l = c(d.join("lnk").to_str().unwrap());
                libc::symlink(t.as_ptr(), l.as_ptr());
                let m = c(d.join("nowhere").to_str().unwrap());
                let l2 = c(d.join("dangle").to_str().unwrap());
                libc::symlink(m.as_ptr(), l2.as_ptr());
            }
            assert_eq!(os_unlink(&p("lnk")), 0, "links are unlinked");
            assert!(d.join("ud").is_dir(), "the target survives");
            assert_eq!(os_unlink(&p("dangle")), 0, "dangling links are unlinked");
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1: `os_copyfile` (R73, Q-10) — 4096-byte chunks, refuse
        /// to overwrite, directory source leaves an empty destination
        /// (vector 21-copyfile).
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn copyfile() {
            let d = dir("copyfile");
            let p = |s: &str| c(d.join(s).to_str().unwrap());
            for n in [0usize, 1, 4095, 4096, 4097, 8192, 10000] {
                let src = d.join(format!("s{n}"));
                std::fs::write(
                    &src,
                    (0..n)
                        .map(|i| ((i * 7 + 3) & 0xff) as u8)
                        .collect::<Vec<u8>>(),
                )
                .unwrap();
                assert_eq!(
                    os_copyfile(&p(format!("s{n}").as_str()), &p(format!("d{n}").as_str())),
                    0
                );
                assert_eq!(
                    std::fs::read(d.join(format!("d{n}"))).unwrap(),
                    std::fs::read(&src).unwrap()
                );
            }
            // destination exists (even empty): -1, untouched
            std::fs::write(d.join("keep.txt"), "precious").unwrap();
            assert_eq!(os_copyfile(&p("s1"), &p("keep.txt")), -1);
            assert_eq!(
                std::fs::read_to_string(d.join("keep.txt")).unwrap(),
                "precious"
            );
            assert_eq!(os_copyfile(&p("s1"), &p("d0")), -1);
            // source missing: -1, no destination created
            assert_eq!(os_copyfile(&p("nosuch.bin"), &p("out.bin")), -1);
            assert!(!d.join("out.bin").exists());
            // destination directory missing
            assert_eq!(os_copyfile(&p("s1"), &p("nodir/out")), -1);
            // destination is an existing directory -> out exists -> -1
            std::fs::create_dir(d.join("dd")).unwrap();
            assert_eq!(os_copyfile(&p("s1"), &p("dd")), -1);
            // Q-10: a directory source returns -1 and leaves an EMPTY
            // destination (fopen(dir, "rb") succeeds, fread fails)
            std::fs::create_dir(d.join("srcdir")).unwrap();
            assert_eq!(os_copyfile(&p("srcdir"), &p("fromdir")), -1);
            assert_eq!(std::fs::metadata(d.join("fromdir")).unwrap().len(), 0);
            // a symbolic link as source is followed
            // SAFETY: test — valid paths for `symlink`.
            unsafe {
                let t = c(d.join("s1").to_str().unwrap());
                let l = c(d.join("lnk").to_str().unwrap());
                libc::symlink(t.as_ptr(), l.as_ptr());
            }
            assert_eq!(os_copyfile(&p("lnk"), &p("viaLink")), 0);
            assert_eq!(
                std::fs::read(d.join("viaLink")).unwrap(),
                std::fs::read(d.join("s1")).unwrap()
            );
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1: the log sink routes platform log lines (shared by
        /// os_dir R76 and os_inhibit U4/U5).
        #[test]
        fn log_sink() {
            use std::sync::mpsc;
            let _lock = super::PLATFORM_SINK_TEST_LOCK.lock().unwrap();
            let (tx, rx) = mpsc::channel();
            set_platform_log_sink(move |level, line| {
                let _ = tx.send((level, line.to_string()));
            });
            log_platform(LOG_DEBUG, "is_dir: stat for x failed, errno: 2");
            let (level, line) = rx.recv().unwrap();
            assert_eq!(
                (level, line.as_str()),
                (LOG_DEBUG, "is_dir: stat for x failed, errno: 2")
            );
            // the sink must not be poisoned by concurrent readers: a
            // second call still works (dl.rs pattern)
            log_platform(LOG_ERROR, "other");
            assert_eq!(rx.recv().unwrap().0, LOG_ERROR);
        }
    }

    /// P1-07.1 Windows half (platform.c / platform-windows.c): the same
    /// seven functions via the wide Win32 APIs — the subtask's Done-when
    /// "tests with unicode and long (>260) paths on Windows". The
    /// `windows-latest` CI job runs these (no MSVC toolchain on the dev
    /// host); the nix vectors stay the cross-platform oracle.
    #[cfg(windows)]
    mod wp30_windows {
        use super::*;

        fn c(s: &str) -> std::ffi::CString {
            std::ffi::CString::new(s).unwrap()
        }

        /// P1-07.1 (Windows, R50): `os_fopen` = UTF-8→UTF-16 + `_wfopen`.
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn fopen_modes_windows() {
            let d = dir("win_fopen");
            let missing = d.join("missing.txt");
            assert!(
                os_fopen(&c(missing.to_str().unwrap()), &c("rb")).is_null(),
                "missing file with rb -> NULL"
            );
            let target = d.join("one.txt");
            let f = os_fopen(&c(target.to_str().unwrap()), &c("wb"));
            assert!(!f.is_null(), "wb creates");
            // SAFETY: `f` is a live C `FILE *` (created above).
            unsafe { crate::winapi::fclose(f) };
            assert!(target.exists());
            // a directory cannot be opened for writing
            assert!(os_fopen(&c(d.to_str().unwrap()), &c("wb")).is_null());
            // a missing parent component fails
            let f = os_fopen(&c(d.join("nodir/x.txt").to_str().unwrap()), &c("wb"));
            assert!(f.is_null());
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1 (Windows, R51): `os_wfopen` round-trips unicode code
        /// points (BMP and astral — the astral goes through surrogate
        /// pairs, which the C 2-byte `wchar_t` reference cannot make).
        /// C platform difference (vs nix, where a surrogate converts to
        /// the empty string -> NULL): a lone surrogate code point is
        /// ACCEPTED by the WinAPI (NTFS allows unpaired surrogates in
        /// names) — the file is created.
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn wfopen_unicode_windows() {
            let d = dir("win_wfopen");
            // BMP + astral, as code points (no terminating 0)
            let wide: Vec<u32> = d
                .join("w-ü-α-한-𐌠.txt")
                .to_str()
                .unwrap()
                .chars()
                .map(u32::from)
                .collect();
            let f = os_wfopen(&wide, &c("wb"));
            assert!(!f.is_null(), "unicode (incl. astral) path opens");
            // SAFETY: `f` is a live C `FILE *` (created above).
            unsafe { crate::winapi::fclose(f) };
            assert!(d.join("w-ü-α-한-𐌠.txt").exists());
            // the `d` prefix as code points, for the surrogate cases
            let dprefix: Vec<u32> = d.to_str().unwrap().chars().map(u32::from).collect();
            // a lone surrogate in a name that does not exist still fails
            let mut wide_missing = dprefix.clone();
            wide_missing.extend([0x5c, 0x77, 0xd800, 0x2e, 0x74, 0x78, 0x74]);
            let f = os_wfopen(&wide_missing, &c("rb"));
            assert!(f.is_null());
            // the lone surrogate passes the wide path through as is, and
            // the WinAPI accepts it (NTFS allows unpaired surrogates in
            // names) — the file is created
            let mut wide_surr = dprefix.clone();
            wide_surr.extend([0x5c, 0x77, 0xd800]);
            let f = os_wfopen(&wide_surr, &c("wb"));
            assert!(
                !f.is_null(),
                "the WinAPI accepts a lone surrogate in the name"
            );
            // SAFETY: `f` is a live C `FILE *` (created above).
            unsafe { crate::winapi::fclose(f) };
            use std::os::windows::ffi::OsStringExt;
            let surr = std::ffi::OsString::from_wide(&[0x77, 0xd800]);
            assert!(
                d.join(&surr).exists(),
                "the surrogate-named file exists in the test dir"
            );
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1 (Windows, R70): `os_mkdir` = `CreateDirectoryW`;
        /// `ERROR_ALREADY_EXISTS` (a directory **and** a file) maps to
        /// `MKDIR_EXISTS`; a backslash is a separator (unlike unix, where
        /// it is an ordinary name character).
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn mkdir_windows() {
            let d = dir("win_mkdir");
            assert_eq!(os_mkdir(&c(d.join("a").to_str().unwrap())), MKDIR_SUCCESS);
            assert_eq!(os_mkdir(&c(d.join("a").to_str().unwrap())), MKDIR_EXISTS);
            std::fs::write(d.join("file.txt"), "x").unwrap();
            // C platform difference: a file name also maps to EXISTS
            assert_eq!(
                os_mkdir(&c(d.join("file.txt").to_str().unwrap())),
                MKDIR_EXISTS
            );
            assert_eq!(
                os_mkdir(&c(d.join("missing/child").to_str().unwrap())),
                MKDIR_ERROR
            );
            assert_eq!(
                os_mkdir(&c(d.join("file.txt/child").to_str().unwrap())),
                MKDIR_ERROR
            );
            // trailing slash is accepted
            assert_eq!(
                os_mkdir(&c(d.join("a/b/").to_str().unwrap())),
                MKDIR_SUCCESS
            );
            // backslash is a SEPARATOR here (unlike unix os_mkdir): the
            // parent "back" does not exist
            assert_eq!(
                os_mkdir(&c(d.join("back\\slash").to_str().unwrap())),
                MKDIR_ERROR
            );
            // the empty path fails (not ALREADY_EXISTS)
            assert_eq!(os_mkdir(&c("")), MKDIR_ERROR);
            // `..` and `.` forms
            assert_eq!(
                os_mkdir(&c(d.join("a/../c").to_str().unwrap())),
                MKDIR_SUCCESS
            );
            assert_eq!(os_mkdir(&c(d.join("./d").to_str().unwrap())), MKDIR_SUCCESS);
            assert_eq!(os_mkdir(&c(d.join("./d").to_str().unwrap())), MKDIR_EXISTS);
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1 (Windows, R71): `os_mkdirs` — the cross-platform C
        /// recursion (backslash→slash, final-component-only result, D-4
        /// empty path), over `CreateDirectoryW`.
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn mkdirs_windows() {
            let d = dir("win_mkdirs");
            let p = |s: &str| c(d.join(s).to_str().unwrap());
            assert_eq!(os_mkdirs(&p("x")), MKDIR_SUCCESS);
            assert_eq!(os_mkdirs(&p("x")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&p("p/q/r/s")), MKDIR_SUCCESS);
            assert!(d.join("p/q/r/s").is_dir());
            assert_eq!(os_mkdirs(&p("p/q/r/s")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&p("u/v/")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&p("w//x///y")), MKDIR_SUCCESS);
            assert_eq!(os_mkdirs(&p("./z/./k")), MKDIR_SUCCESS);
            // backslashes are separators (converted to `/`, which
            // CreateDirectoryW accepts)
            assert_eq!(os_mkdirs(&p(r"b1\b2\b3")), MKDIR_SUCCESS);
            assert!(d.join("b1/b2/b3").is_dir());
            assert_eq!(os_mkdirs(&p(r"m1/m2\m3")), MKDIR_SUCCESS);
            // a regular file in the way: itself -> exists, under it -> -1
            std::fs::write(d.join("f.txt"), "x").unwrap();
            assert_eq!(os_mkdirs(&p("f.txt")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&p("f.txt/sub")), MKDIR_ERROR);
            assert_eq!(os_mkdirs(&p("f.txt/sub/deeper")), MKDIR_ERROR);
            assert!(!d.join("f.txt/sub").exists());
            // `.`/`..`/`./` -> 1
            assert_eq!(os_mkdirs(&c(".")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&c("..")), MKDIR_EXISTS);
            assert_eq!(os_mkdirs(&c("./")), MKDIR_EXISTS);
            // D-4: the empty path must not crash (vector 37)
            assert_eq!(os_mkdirs(&c("")), MKDIR_ERROR);
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1 (Windows, R72): `os_rename` = `MoveFileExW` with
        /// `MOVEFILE_REPLACE_EXISTING` — the nix rules plus the platform
        /// differences: a directory onto a FILE target succeeds, and a
        /// directory onto an existing directory never replaces it.
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn rename_windows() {
            let d = dir("win_rename");
            let p = |s: &str| c(d.join(s).to_str().unwrap());
            std::fs::write(d.join("a.txt"), "A").unwrap();
            assert_eq!(os_rename(&p("a.txt"), &p("c.txt")), 0);
            assert_eq!(std::fs::read_to_string(d.join("c.txt")).unwrap(), "A");
            assert!(!d.join("a.txt").exists());
            std::fs::write(d.join("b.txt"), "B").unwrap();
            // replaces an existing file target
            assert_eq!(os_rename(&p("c.txt"), &p("b.txt")), 0);
            assert_eq!(std::fs::read_to_string(d.join("b.txt")).unwrap(), "A");
            assert_eq!(os_rename(&p("missing.txt"), &p("x.txt")), -1);
            assert_eq!(os_rename(&p("b.txt"), &p("nodir/b.txt")), -1);
            // directories: file onto dir fails; a dir onto a FILE target
            // succeeds (C platform difference — see below); a dir onto an
            // existing dir never replaces it
            std::fs::create_dir(d.join("d1")).unwrap();
            std::fs::create_dir(d.join("d2")).unwrap();
            std::fs::write(d.join("d1/in"), "X").unwrap();
            assert_eq!(os_rename(&p("d1"), &p("d3")), 0);
            assert_eq!(os_rename(&p("b.txt"), &p("d2")), -1, "file onto dir");
            // C platform difference (vs nix `rename(2)`): a directory
            // onto a FILE target succeeds — the file is replaced by the
            // directory
            assert_eq!(
                os_rename(&p("d3"), &p("b.txt")),
                0,
                "dir onto file (Windows)"
            );
            assert!(d.join("b.txt").is_dir());
            // dir onto an existing dir fails — even when the target is
            // empty (the nix "empty dir replaces" rule does not apply)
            std::fs::write(d.join("d2/x"), "x").unwrap();
            assert_eq!(
                os_rename(&p("b.txt"), &p("d2")),
                -1,
                "dir onto non-empty dir"
            );
            std::fs::remove_file(d.join("d2/x")).unwrap();
            assert_eq!(
                os_rename(&p("b.txt"), &p("d2")),
                -1,
                "dir onto empty dir (Windows)"
            );
            // renaming onto itself succeeds
            std::fs::write(d.join("f1.txt"), "F").unwrap();
            assert_eq!(os_rename(&p("f1.txt"), &p("f1.txt")), 0);
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1 (Windows, R72): `os_unlink` = `DeleteFileW` — files,
        /// not directories.
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn unlink_windows() {
            let d = dir("win_unlink");
            let p = |s: &str| c(d.join(s).to_str().unwrap());
            std::fs::write(d.join("s.txt"), "S").unwrap();
            assert_eq!(os_unlink(&p("s.txt")), 0);
            assert_eq!(os_unlink(&p("s.txt")), -1);
            std::fs::create_dir(d.join("ud")).unwrap();
            assert_eq!(os_unlink(&p("ud")), -1, "unlink of a directory fails");
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1 (Windows, R73): `os_copyfile` = `CopyFileW` — byte
        /// exact; C parity with the nix half: an existing destination is
        /// REFUSED (Q-10 — `CopyFileW` with `bFailIfExists` TRUE) and the
        /// file is not modified; a directory source fails with NO
        /// destination created (the nix Q-10 empty-destination quirk does
        /// not apply).
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn copyfile_windows() {
            let d = dir("win_copyfile");
            let p = |s: &str| c(d.join(s).to_str().unwrap());
            for n in [0usize, 1, 4095, 4096, 4097, 8192, 10000] {
                let src = d.join(format!("s{n}"));
                std::fs::write(
                    &src,
                    (0..n)
                        .map(|i| ((i * 7 + 3) & 0xff) as u8)
                        .collect::<Vec<u8>>(),
                )
                .unwrap();
                assert_eq!(
                    os_copyfile(&p(format!("s{n}").as_str()), &p(format!("d{n}").as_str())),
                    0
                );
                assert_eq!(
                    std::fs::read(d.join(format!("d{n}"))).unwrap(),
                    std::fs::read(&src).unwrap()
                );
            }
            // C parity with the nix half (Q-10): an existing destination
            // is REFUSED and the file is not modified
            std::fs::write(d.join("keep.txt"), "precious").unwrap();
            assert_eq!(
                os_copyfile(&p("s1"), &p("keep.txt")),
                -1,
                "existing destination refused, last error {}",
                // SAFETY: `GetLastError` reads the calling thread's TLS error
                // code, just set by the `CopyFileW` inside `os_copyfile`
                // above (no other Win32 call in between on this thread).
                unsafe { crate::winapi::GetLastError() }
            );
            assert_eq!(
                std::fs::read_to_string(d.join("keep.txt")).unwrap(),
                "precious"
            );
            // source missing: -1, no destination created
            assert_eq!(os_copyfile(&p("nosuch.bin"), &p("out.bin")), -1);
            assert!(!d.join("out.bin").exists());
            // destination directory missing
            assert_eq!(os_copyfile(&p("s1"), &p("nodir/out")), -1);
            // a directory source fails, and (unlike the nix Q-10 quirk)
            // leaves NO destination
            std::fs::create_dir(d.join("srcdir")).unwrap();
            assert_eq!(os_copyfile(&p("srcdir"), &p("fromdir")), -1);
            assert!(!d.join("fromdir").exists());
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1 (Windows): unicode AND long (>260 UTF-16 units) paths
        /// — the subtask's Done-when. Beyond MAX_PATH, the un-converting
        /// calls (fopen/rename/copyfile/unlink) are exercised with the
        /// `\\?\` prefix — it lifts the limit without per-process
        /// long-path awareness (neither this test process nor the pinned
        /// obs-studio manifest declares awareness). `os_mkdirs` runs just
        /// below 260: its C-parity backslash→slash conversion mangles a
        /// `\\?\` prefix (the C reference is equally limited), and a
        /// plain >260 mkdir needs an aware host.
        #[test]
        #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
        fn long_and_unicode_paths_windows() {
            let d = dir("win_long");
            // 60-unit unicode components: the base stays under MAX_PATH
            // (so `os_mkdirs` works), the file names push it over
            let c1: String = "üα한".repeat(20);
            let c2: String = "βγδ".repeat(20);
            let base = d.join(&c1).join(&c2);
            let base_s = base.to_str().unwrap();
            let base_units = base_s.encode_utf16().count();
            assert!(
                base_units < 260,
                "the mkdirs base must stay under MAX_PATH, got {base_units}"
            );
            assert_eq!(os_mkdirs(&c(base_s)), MKDIR_SUCCESS);
            // the `\\?\` prefix lifts MAX_PATH for the un-converting APIs
            let q = |s: &str| {
                let prefixed = format!("\\\\?\\{s}");
                c(&prefixed)
            };
            // astral file name: 75 astral chars = 150 UTF-16 units
            let fname: String = format!("long-{}.txt", "𐌠𐌰𐌱".repeat(25));
            let deep = format!("{base_s}\\{fname}");
            let units = deep.encode_utf16().count();
            assert!(
                units > 260,
                "the test must exercise >260-unit paths, got {units}"
            );
            let f = os_fopen(&q(&deep), &c("wb"));
            assert!(!f.is_null(), "wb creates at >260 units");
            // SAFETY: `f` is a live C `FILE *` (created above).
            unsafe { crate::winapi::fclose(f) };
            // `os_file_exists` (std) adds the prefix itself — plain path
            let deep_path = d.join(&c1).join(&c2).join(&fname);
            assert!(os_file_exists(deep_path.as_path()));
            // rename + copyfile + unlink at length
            let moved = format!("{base_s}\\moved.txt");
            let copy = format!("{base_s}\\copy.txt");
            assert_eq!(os_rename(&q(&deep), &q(&moved)), 0);
            assert!(os_file_exists(
                d.join(&c1).join(&c2).join("moved.txt").as_path()
            ));
            assert_eq!(os_copyfile(&q(&moved), &q(&copy)), 0);
            assert_eq!(os_unlink(&q(&copy)), 0);
            assert!(!os_file_exists(
                d.join(&c1).join(&c2).join("copy.txt").as_path()
            ));
            fs::remove_dir_all(&d).unwrap();
        }

        /// P1-07.1 (Windows, S-023-R23 / bug audit S1(a)): a leading
        /// UTF-8 BOM in a byte path is stripped before the wide
        /// conversion (the C Windows `utf8_to_wchar` does, `has_utf8_bom`);
        /// no BOM: unchanged; a BOM-only path -> the empty path. The
        /// trailing 0 is the converter's terminator (the `wide` contract
        /// of the other calls excludes it; the WinAPI calls include it).
        #[test]
        fn cstr_to_wide_strips_bom() {
            use std::ffi::CString;
            let b = CString::new([0xefu8, 0xbb, 0xbf, b'o', b'b', b's']).unwrap();
            assert_eq!(
                cstr_to_wide(&b),
                vec![b'o' as u16, b'b' as u16, b's' as u16, 0]
            );
            let p = c("obs.ini");
            assert_eq!(
                cstr_to_wide(&p),
                vec![
                    b'o' as u16,
                    b'b' as u16,
                    b's' as u16,
                    b'.' as u16,
                    b'i' as u16,
                    b'n' as u16,
                    b'i' as u16,
                    0
                ]
            );
            let bom_only = CString::new([0xefu8, 0xbb, 0xbf]).unwrap();
            assert_eq!(cstr_to_wide(&bom_only), vec![0]);
        }
    }
}
