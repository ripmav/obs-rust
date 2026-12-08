//! P1-09.5 (WP-43): the C ABI for `util/config-file.c` (S-007) — the full
//! `config_t` surface (the 32 EXPORT symbols of `libobs/util/config-file.h`).
//!
//! The C handle is opaque (`typedef struct config_data config_t`) in both
//! builds, so the bridge is the only place that knows what lives behind
//! it. The layout: one `Box<CHandle>` per config holding the crate
//! [`obs_util::config::Config`] (the P1-09.1/.2/.3 port) — the C
//! `config_t *` is the box address — plus the C-owned string slots that
//! implement the pointer-stability contract (below). The global
//! `HANDLE_MAP` registry resolves a C pointer back to its box (the
//! P1-27.6 properties-bridge pattern).
//!
//! Pointer stability (S-007-R10: "The pointer is valid until the item
//! changes, is removed, or the config is closed"; R06: sections are
//! never removed): the crate returns a borrow that dies with the call,
//! so each (map, section, name) key keeps one C-owned (`bstrdup`) copy
//! in the handle. A getter returns the stored pointer while the value
//! text is unchanged — the same pointer across calls, like the C
//! `item->value` — and refreshes it (freeing the old copy) when the
//! value changes; a removal or `config_close` frees the copy, so a
//! pointer from before that call is stale, exactly as in C. Section
//! names get one slot per section (created on first use; a section name
//! never changes and sections are never removed).
//!
//! All semantics — the reader (Q-1/Q-4/Q-5/R-D3), the typed conversions
//! (R11-R13), the default fallback (R09/R10), the save format (§4.2),
//! and `config_save_safe`'s temp/backup rename (R05, through the
//! crate's `os_safe_replace`) — live in the crate; the bridge is thin
//! routing plus the string slots and the two C error logs the crate
//! cannot emit (it has no logger — the properties bridge's "warnings the
//! crate documents but cannot emit" precedent):
//!
//! - `config_save_safe` with a NULL/empty `temp_ext` logs
//!   `"config_save_safe: invalid temporary extension specified"`
//!   (R05; vector `08-save-safe-and-files`);
//! - a `CONFIG_FILENOTFOUND` from `config_save_safe` — any failure of
//!   the temp open (missing parent, a read-only target directory,
//!   EROFS: C maps *every* `os_fopen` failure there, the crate does
//!   the same) — logs `"config_save_safe: failed to write to <temp>"`
//!   (R05). A `CONFIG_ERROR` from the same call is not logged: through
//!   the crate's public API the bridge cannot tell its three sources
//!   apart — a Q-2 empty config (C errors it too — glibc's
//!   `fwrite(buf, 0, 1, f)` returns 0 — and logs it) or a failed temp
//!   write after a successful open (C logs it) versus a failed
//!   `os_safe_replace` (C does not log) — and logging would mis-log
//!   the replace-failure case, so it stays unlogged.
//!
//! NULL handling: the C reference dereferences a NULL `config_t`,
//! section, or name (UB there). The bridge is defensive in the
//! unvectorized cases: NULL config -> the missing-value result
//! (NULL/0/false/0.0) or `CONFIG_ERROR`/no-op, a NULL section/name in a
//! setter is a no-op, in a getter the missing-value result.
//!
//! This surface has no function-pointer parameters (verified against
//! all 32 declarations), so the P1-27.6 F-2 `Option<fn>` lesson does
//! not apply.

use std::collections::HashMap;
use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_void};
use std::sync::Mutex;

use obs_util::config as oconfig;
use oconfig::{CONFIG_ERROR, CONFIG_FILENOTFOUND, CONFIG_SUCCESS, Config, ConfigOpenType};

use crate::abi_common::{bfree, bstrdup_bytes, c_bytes};
use crate::{LOG_ERROR, blog};

/// The C `config_t` behind a handle: the crate config plus the C-owned
/// string slots (the S-007-R10/R06 stability storage, see the module
/// docs).
struct CConfig {
    config: Box<Config>,
    /// The file bound at open/create (the crate's private field, kept
    /// here so the R05 error log can name the temp path without the
    /// crate exposing it); `None` for a memory config.
    file: Option<std::path::PathBuf>,
    /// One slot per user section (insertion order; sections are never
    /// removed, R06), `NULL` slots filled on first `config_get_section`.
    section_names: Vec<*mut c_char>,
    /// `(is_default, section, name) -> C-owned value copy` (the R10
    /// slots; a user and a default value with the same section/name are
    /// different slots).
    values: HashMap<(bool, String, String), *mut c_char>,
}

impl Drop for CConfig {
    fn drop(&mut self) {
        for &p in &self.section_names {
            if !p.is_null() {
                // SAFETY: a live `bstrdup` slot, freed exactly once (this drop).
                unsafe { bfree(p) };
            }
        }
        for &p in self.values.values() {
            if !p.is_null() {
                // SAFETY: as above.
                unsafe { bfree(p) };
            }
        }
    }
}

#[derive(Clone, Copy)]
struct BoxPtr(*mut c_void);
// SAFETY: the box is never shared across threads — every C call resolves it on the calling thread (the C flow is single-threaded; the registry exists to resolve a pointer during a live call).
unsafe impl Send for BoxPtr {}

static HANDLE_MAP: Mutex<Option<HashMap<usize, BoxPtr>>> = Mutex::new(None);

fn with_map<R>(f: impl FnOnce(&mut HashMap<usize, BoxPtr>) -> R) -> R {
    let mut m = HANDLE_MAP.lock().unwrap();
    let map = m.get_or_insert_with(HashMap::new);
    f(map)
}

/// Register a fresh box as a live C handle (returns the box address).
fn register(config: Box<Config>, file: Option<std::path::PathBuf>) -> *mut c_void {
    let boxed = Box::new(CConfig {
        config,
        file,
        section_names: vec![],
        values: HashMap::new(),
    });
    let ptr: *mut c_void = Box::into_raw(boxed) as *mut c_void;
    with_map(|m| {
        m.insert(ptr as usize, BoxPtr(ptr));
    });
    ptr
}

/// # Safety
/// `ptr` must be a non-dangling handle stored in the registry by this
/// module (the entry outlives every C call that can reach it).
fn config_of(ptr: *mut c_void) -> Option<&'static CConfig> {
    let p = with_map(|m| m.get(&(ptr as usize)).copied().map(|p| p.0))?;
    // SAFETY: `p` is a box address stored in this module's registry.
    Some(unsafe { &*(p as *const CConfig) })
}

/// # Safety
/// As [`config_of`].
fn config_of_mut(ptr: *mut c_void) -> Option<&'static mut CConfig> {
    let p = with_map(|m| m.get_mut(&(ptr as usize)).copied().map(|p| p.0))?;
    // SAFETY: `p` is a box address stored in this module's registry.
    Some(unsafe { &mut *(p as *mut CConfig) })
}

/// Free a live handle (the box drop frees the string slots).
fn unregister(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    if with_map(|m| m.remove(&(ptr as usize)).is_some()) {
        // SAFETY: the registry entry (checked above) owns the box.
        unsafe { drop(Box::from_raw(ptr as *mut CConfig)) };
    }
}

/// A NULL-safe C string as a lossy owned `String` (the crate stores
/// `String`s; non-UTF-8 bytes are U+FFFD-replaced — the conformance
/// vectors are ASCII; the properties bridge's `cstr` precedent).
fn cstr(p: *const c_char) -> Option<String> {
    c_bytes(p).map(|b| String::from_utf8_lossy(b).into_owned())
}

/// A NULL-safe C string as a `Path` (same lossy rule as [`cstr`]).
fn cpath(p: *const c_char) -> Option<std::path::PathBuf> {
    cstr(p).map(std::path::PathBuf::from)
}

/// The R10 slot for `(is_default, section, name)`: the stored C copy
/// while the value text is unchanged, a refreshed copy after a change,
/// `NULL` (slot freed) when the value is missing.
///
/// # Safety
/// `cc` is a live handle; the C strings it stores are `bstrdup` blocks.
fn value_slot(cc: &mut CConfig, is_default: bool, section: &str, name: &str) -> *const c_char {
    let key = (is_default, section.to_string(), name.to_string());
    let current = if is_default {
        oconfig::config_get_default_string(&cc.config, section, name)
    } else {
        oconfig::config_get_string(&cc.config, section, name)
    };
    match current {
        Some(v) => {
            let stale = cc
                .values
                .get(&key)
                .map(|p| {
                    // SAFETY: a live `bstrdup` slot (checked non-NULL below).
                    let cs = unsafe { CStr::from_ptr(*p as *const c_char) };
                    cs.to_bytes() != v.as_bytes()
                })
                .unwrap_or(true);
            if stale {
                let old = cc
                    .values
                    // SAFETY: a `bstrdup` block stored in the handle slots, freed by `CConfig::drop`.
                    .insert(key.clone(), unsafe { bstrdup_bytes(v.as_bytes()) });
                if let Some(old) = old {
                    // SAFETY: the replaced slot, freed exactly once.
                    unsafe { bfree(old) };
                }
            }
            // SAFETY: the (possibly refreshed) slot is a live `bstrdup` block.
            cc.values[&key] as *const c_char
        }
        None => {
            // Item removed (or never existed): the pointer is stale from
            // now (C frees the item; R10).
            if let Some(old) = cc.values.remove(&key) {
                // SAFETY: the removed slot, freed exactly once.
                unsafe { bfree(old) };
            }
            std::ptr::null_mut()
        }
    }
}

/// `EXPORT config_t *config_create(const char *file)`
///
/// # Safety
/// `file` is NULL or a live NUL-terminated string (borrowed only for
/// the copy). NULL returns NULL (the C reference would dereference it).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_create(file: *const c_char) -> *mut c_void {
    let Some(path) = cpath(file) else {
        return std::ptr::null_mut();
    };
    match oconfig::config_create(&path) {
        Some(config) => register(config, Some(path)),
        None => std::ptr::null_mut(),
    }
}

/// `EXPORT int config_open(config_t **config, const char *file,
/// enum config_open_type open_type)`
///
/// # Safety
/// `config` is NULL or points to an initialized (possibly NULL, or
/// this module's live) handle; `file` is NULL or a live NUL-terminated
/// string (borrowed only for the copy). A previous `*config` handle is
/// freed when overwritten (the C reference leaks it; strictly better).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_open(
    config: *mut *mut c_void,
    file: *const c_char,
    open_type: c_int,
) -> c_int {
    if config.is_null() {
        return CONFIG_ERROR;
    }
    let Some(path) = cpath(file) else {
        return CONFIG_ERROR;
    };
    let ty = match open_type {
        1 => ConfigOpenType::Always,
        _ => ConfigOpenType::Existing,
    };
    let mut tmp: Option<Box<Config>> = None;
    let rc = oconfig::config_open(&mut tmp, &path, ty);
    // SAFETY: `config` is non-NULL (checked above) and live for the call.
    unsafe {
        let old = *config;
        unregister(old);
        *config = if rc == CONFIG_SUCCESS {
            register(tmp.take().expect("success set the config"), Some(path))
        } else {
            std::ptr::null_mut()
        };
    }
    rc
}

/// `EXPORT int config_open_string(config_t **config, const char *str)`
///
/// # Safety
/// As [`config_open`] (`config` points to an initialized handle; `str`
/// NULL or a live NUL-terminated string — `NULL` parses as empty, the
/// C reference would dereference it; a previous `*config` handle is
/// freed when overwritten).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_open_string(config: *mut *mut c_void, str: *const c_char) -> c_int {
    if config.is_null() {
        return CONFIG_ERROR;
    }
    let text = cstr(str).unwrap_or_default();
    let mut tmp: Option<Box<Config>> = None;
    let rc = oconfig::config_open_string(&mut tmp, &text);
    // SAFETY: `config` is non-NULL (checked above) and live for the call.
    unsafe {
        let old = *config;
        unregister(old);
        *config = if rc == CONFIG_SUCCESS {
            register(
                tmp.take().expect("config_open_string always succeeds"),
                None,
            )
        } else {
            std::ptr::null_mut()
        };
    }
    rc
}

/// `EXPORT int config_save(config_t *config)`
///
/// # Safety
/// `config` is NULL or a live handle (NULL -> `CONFIG_ERROR`, C
/// behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_save(config: *mut c_void) -> c_int {
    config_of(config)
        .map(|cc| oconfig::config_save(&cc.config))
        .unwrap_or(CONFIG_ERROR)
}

/// `EXPORT int config_save_safe(config_t *config, const char *temp_ext,
/// const char *backup_ext)`
///
/// # Safety
/// `config` is NULL or a live handle (NULL -> `CONFIG_ERROR`, C
/// behaviour); `temp_ext`/`backup_ext` are NULL or live NUL-terminated
/// strings (borrowed only for the copies; a NULL `backup_ext` means no
/// backup, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_save_safe(
    config: *mut c_void,
    temp_ext: *const c_char,
    backup_ext: *const c_char,
) -> c_int {
    let Some(cc) = config_of_mut(config) else {
        return CONFIG_ERROR;
    };
    let Some(temp_ext) = cstr(temp_ext) else {
        blog(
            LOG_ERROR,
            "config_save_safe: invalid temporary extension specified",
        );
        return CONFIG_ERROR;
    };
    if temp_ext.is_empty() {
        blog(
            LOG_ERROR,
            "config_save_safe: invalid temporary extension specified",
        );
        return CONFIG_ERROR;
    }
    let backup_ext = cstr(backup_ext).unwrap_or_default();
    let rc = oconfig::config_save_safe(&cc.config, &temp_ext, &backup_ext);
    if rc == CONFIG_FILENOTFOUND {
        // The temp path could not be opened for writing (R05's log; the
        // FILENOTFOUND return only the temp write can produce — see the
        // module docs for the CONFIG_ERROR ambiguity). The temp path is
        // built like the crate's `join_ext` (leading dot not doubled).
        if let Some(file) = &cc.file {
            let ext = temp_ext.strip_prefix('.').unwrap_or(&temp_ext);
            let temp = file.to_string_lossy().into_owned() + "." + ext;
            blog(
                LOG_ERROR,
                &format!("config_save_safe: failed to write to {temp}"),
            );
        }
    }
    rc
}

/// `EXPORT void config_close(config_t *config)`
///
/// # Safety
/// `config` is NULL or a live handle (NULL is a no-op, R16).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_close(config: *mut c_void) {
    unregister(config);
}

/// `EXPORT size_t config_num_sections(config_t *config)`
///
/// # Safety
/// `config` is NULL or a live handle (NULL -> 0, defensive — the C
/// reference would crash).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_num_sections(config: *mut c_void) -> usize {
    config_of(config)
        .map(|cc| oconfig::config_num_sections(&cc.config))
        .unwrap_or(0)
}

/// `EXPORT const char *config_get_section(config_t *config, size_t idx)`
///
/// # Safety
/// `config` is NULL or a live handle (NULL/out of range -> NULL, C
/// behaviour for out of range). The pointer is valid until
/// `config_close` (R06: sections are never removed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_section(config: *mut c_void, idx: usize) -> *const c_char {
    let Some(cc) = config_of_mut(config) else {
        return std::ptr::null_mut();
    };
    let Some(name) = oconfig::config_get_section(&cc.config, idx) else {
        return std::ptr::null_mut();
    };
    while cc.section_names.len() <= idx {
        cc.section_names.push(std::ptr::null_mut());
    }
    if cc.section_names[idx].is_null() {
        // SAFETY: a `bstrdup` block stored in the handle, freed by its Drop.
        cc.section_names[idx] = unsafe { bstrdup_bytes(name.as_bytes()) };
    }
    *cc.section_names.get(idx).unwrap() as *const c_char
}

/// `EXPORT void config_set_string(config_t *config, const char *section,
/// const char *name, const char *value)`
///
/// # Safety
/// `config` is NULL or a live handle; the strings are NULL or live
/// NUL-terminated (borrowed only for the copy; a NULL `value` stores
/// `""`, R07; a NULL `section`/`name` is a no-op — the C reference
/// would dereference it).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_set_string(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
    value: *const c_char,
) {
    let Some(cc) = config_of_mut(config) else {
        return;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return;
    };
    oconfig::config_set_string(&mut cc.config, &section, &name, cstr(value).as_deref())
}

/// `EXPORT void config_set_int(config_t *config, const char *section,
/// const char *name, int64_t value)`
///
/// # Safety
/// As [`config_set_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_set_int(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
    value: i64,
) {
    let Some(cc) = config_of_mut(config) else {
        return;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return;
    };
    oconfig::config_set_int(&mut cc.config, &section, &name, value)
}

/// `EXPORT void config_set_uint(config_t *config, const char *section,
/// const char *name, uint64_t value)`
///
/// # Safety
/// As [`config_set_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_set_uint(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
    value: u64,
) {
    let Some(cc) = config_of_mut(config) else {
        return;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return;
    };
    oconfig::config_set_uint(&mut cc.config, &section, &name, value)
}

/// `EXPORT void config_set_bool(config_t *config, const char *section,
/// const char *name, bool value)`
///
/// # Safety
/// As [`config_set_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_set_bool(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
    value: bool,
) {
    let Some(cc) = config_of_mut(config) else {
        return;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return;
    };
    oconfig::config_set_bool(&mut cc.config, &section, &name, value)
}

/// `EXPORT void config_set_double(config_t *config, const char *section,
/// const char *name, double value)`
///
/// # Safety
/// As [`config_set_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_set_double(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
    value: f64,
) {
    let Some(cc) = config_of_mut(config) else {
        return;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return;
    };
    oconfig::config_set_double(&mut cc.config, &section, &name, value)
}

/// `EXPORT const char *config_get_string(config_t *config,
/// const char *section, const char *name)`
///
/// # Safety
/// `config` is NULL or a live handle; the strings are NULL or live
/// NUL-terminated (borrowed only for the copy; NULL -> the
/// missing-value result, defensive). The pointer is valid until the
/// value changes, is removed, or the config is closed (R10).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_string(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> *const c_char {
    let Some(cc) = config_of_mut(config) else {
        return std::ptr::null_mut();
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return std::ptr::null_mut();
    };
    value_slot(cc, false, &section, &name)
}

/// `EXPORT int64_t config_get_int(config_t *config, const char *section,
/// const char *name)`
///
/// # Safety
/// As [`config_get_string`] (NULL -> 0, defensive).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_int(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> i64 {
    let Some(cc) = config_of_mut(config) else {
        return 0;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return 0;
    };
    oconfig::config_get_int(&cc.config, &section, &name)
}

/// `EXPORT uint64_t config_get_uint(config_t *config, const char *section,
/// const char *name)`
///
/// # Safety
/// As [`config_get_int`] (NULL -> 0, defensive).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_uint(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> u64 {
    let Some(cc) = config_of_mut(config) else {
        return 0;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return 0;
    };
    oconfig::config_get_uint(&cc.config, &section, &name)
}

/// `EXPORT bool config_get_bool(config_t *config, const char *section,
/// const char *name)`
///
/// # Safety
/// As [`config_get_int`] (NULL -> false, defensive).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_bool(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> bool {
    let Some(cc) = config_of_mut(config) else {
        return false;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return false;
    };
    oconfig::config_get_bool(&cc.config, &section, &name)
}

/// `EXPORT double config_get_double(config_t *config, const char *section,
/// const char *name)`
///
/// # Safety
/// As [`config_get_int`] (NULL -> 0.0, defensive).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_double(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> f64 {
    let Some(cc) = config_of_mut(config) else {
        return 0.0;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return 0.0;
    };
    oconfig::config_get_double(&cc.config, &section, &name)
}

/// `EXPORT bool config_remove_value(config_t *config, const char *section,
/// const char *name)`
///
/// # Safety
/// As [`config_get_string`] (NULL -> false, defensive). Removal frees
/// the R10 slot (a pointer from before the call is stale, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_remove_value(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> bool {
    let Some(cc) = config_of_mut(config) else {
        return false;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return false;
    };
    let removed = oconfig::config_remove_value(&mut cc.config, &section, &name);
    if removed {
        // The user item is gone: its pointer is stale from now (R10).
        if let Some(old) = cc.values.remove(&(false, section.clone(), name.clone())) {
            // SAFETY: the removed slot, freed exactly once.
            unsafe { bfree(old) };
        }
    }
    removed
}

/// `EXPORT int config_open_defaults(config_t *config, const char *file)`
///
/// # Safety
/// `config` is NULL or a live handle (NULL -> `CONFIG_ERROR`, C
/// behaviour); `file` is NULL or a live NUL-terminated string
/// (borrowed only for the copy; NULL -> `CONFIG_ERROR`, defensive).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_open_defaults(config: *mut c_void, file: *const c_char) -> c_int {
    let Some(cc) = config_of_mut(config) else {
        return CONFIG_ERROR;
    };
    let Some(path) = cpath(file) else {
        return CONFIG_ERROR;
    };
    oconfig::config_open_defaults(&mut cc.config, &path)
}

/// `EXPORT void config_set_default_string(config_t *config,
/// const char *section, const char *name, const char *value)`
///
/// # Safety
/// As [`config_set_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_set_default_string(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
    value: *const c_char,
) {
    let Some(cc) = config_of_mut(config) else {
        return;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return;
    };
    oconfig::config_set_default_string(&mut cc.config, &section, &name, cstr(value).as_deref())
}

/// `EXPORT void config_set_default_int(config_t *config,
/// const char *section, const char *name, int64_t value)`
///
/// # Safety
/// As [`config_set_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_set_default_int(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
    value: i64,
) {
    let Some(cc) = config_of_mut(config) else {
        return;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return;
    };
    oconfig::config_set_default_int(&mut cc.config, &section, &name, value)
}

/// `EXPORT void config_set_default_uint(config_t *config,
/// const char *section, const char *name, uint64_t value)`
///
/// # Safety
/// As [`config_set_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_set_default_uint(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
    value: u64,
) {
    let Some(cc) = config_of_mut(config) else {
        return;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return;
    };
    oconfig::config_set_default_uint(&mut cc.config, &section, &name, value)
}

/// `EXPORT void config_set_default_bool(config_t *config,
/// const char *section, const char *name, bool value)`
///
/// # Safety
/// As [`config_set_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_set_default_bool(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
    value: bool,
) {
    let Some(cc) = config_of_mut(config) else {
        return;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return;
    };
    oconfig::config_set_default_bool(&mut cc.config, &section, &name, value)
}

/// `EXPORT void config_set_default_double(config_t *config,
/// const char *section, const char *name, double value)`
///
/// # Safety
/// As [`config_set_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_set_default_double(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
    value: f64,
) {
    let Some(cc) = config_of_mut(config) else {
        return;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return;
    };
    oconfig::config_set_default_double(&mut cc.config, &section, &name, value)
}

/// `EXPORT const char *config_get_default_string(config_t *config,
/// const char *section, const char *name)`
///
/// # Safety
/// As [`config_get_string`] (defaults map only; the stability contract
/// is the same, R10).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_default_string(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> *const c_char {
    let Some(cc) = config_of_mut(config) else {
        return std::ptr::null_mut();
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return std::ptr::null_mut();
    };
    value_slot(cc, true, &section, &name)
}

/// `EXPORT int64_t config_get_default_int(config_t *config,
/// const char *section, const char *name)`
///
/// # Safety
/// As [`config_get_int`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_default_int(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> i64 {
    let Some(cc) = config_of_mut(config) else {
        return 0;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return 0;
    };
    oconfig::config_get_default_int(&cc.config, &section, &name)
}

/// `EXPORT uint64_t config_get_default_uint(config_t *config,
/// const char *section, const char *name)`
///
/// # Safety
/// As [`config_get_uint`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_default_uint(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> u64 {
    let Some(cc) = config_of_mut(config) else {
        return 0;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return 0;
    };
    oconfig::config_get_default_uint(&cc.config, &section, &name)
}

/// `EXPORT bool config_get_default_bool(config_t *config,
/// const char *section, const char *name)`
///
/// # Safety
/// As [`config_get_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_default_bool(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> bool {
    let Some(cc) = config_of_mut(config) else {
        return false;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return false;
    };
    oconfig::config_get_default_bool(&cc.config, &section, &name)
}

/// `EXPORT double config_get_default_double(config_t *config,
/// const char *section, const char *name)`
///
/// # Safety
/// As [`config_get_double`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_get_default_double(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> f64 {
    let Some(cc) = config_of_mut(config) else {
        return 0.0;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return 0.0;
    };
    oconfig::config_get_default_double(&cc.config, &section, &name)
}

/// `EXPORT bool config_has_user_value(config_t *config, const char *section,
/// const char *name)`
///
/// # Safety
/// As [`config_get_string`] (NULL -> false, defensive).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_has_user_value(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> bool {
    let Some(cc) = config_of_mut(config) else {
        return false;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return false;
    };
    oconfig::config_has_user_value(&cc.config, &section, &name)
}

/// `EXPORT bool config_has_default_value(config_t *config,
/// const char *section, const char *name)`
///
/// # Safety
/// As [`config_has_user_value`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn config_has_default_value(
    config: *mut c_void,
    section: *const c_char,
    name: *const c_char,
) -> bool {
    let Some(cc) = config_of_mut(config) else {
        return false;
    };
    let (Some(section), Some(name)) = (cstr(section), cstr(name)) else {
        return false;
    };
    oconfig::config_has_default_value(&cc.config, &section, &name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LogHandler, base_set_log_handler};
    use std::ffi::{CStr, CString};

    // The C R21 capture (the `va_list` handler cannot be defined in
    // Rust — the same helper file the logging scenario tests use).
    unsafe extern "C" {
        fn log_test_cap_store(lvl: c_int, fmt: *const c_char, args: *mut c_void, p: *mut c_void);
        fn log_test_cap_last(lvl: *mut c_int) -> *const c_char;
    }

    /// The last captured formatted message + level.
    fn last_log() -> (c_int, String) {
        let mut lvl: c_int = -1;
        // SAFETY: `lvl` is live for the call; the returned pointer is valid until the next log call.
        let ptr = unsafe { log_test_cap_last(&mut lvl) };
        // SAFETY: `ptr` is the capture buffer (checked non-NULL below for the C-string read).
        let s = if ptr.is_null() {
            String::new()
        } else {
            // SAFETY: a live NUL-terminated slot (checked non-NULL above).
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned()
        };
        (lvl, s)
    }

    fn dir(label: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("obs_ffi_abi_config_{label}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    /// The saved bytes of `path` (`None` if the file is missing).
    fn read_file(path: &std::path::Path) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }

    #[test]
    #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
    fn create_open_close_and_null_safety() {
        let d = dir("create");
        // R01: a missing parent directory fails -> NULL
        // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
        assert!(unsafe { config_create(c("nosuchdir/x.ini").as_ptr()) }.is_null());
        let f = d.join("a.ini");
        // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
        let h = unsafe { config_create(c(f.to_str().unwrap()).as_ptr()) };
        assert!(!h.is_null());
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_close(h) };

        // NULL out params -> CONFIG_ERROR (C behaviour)
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe { config_open(std::ptr::null_mut(), c(f.to_str().unwrap()).as_ptr(), 0) },
            CONFIG_ERROR
        );
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe { config_open_string(std::ptr::null_mut(), c("").as_ptr()) },
            CONFIG_ERROR
        );

        // NULL handles: the documented defensive results (the C reference
        // would crash)
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        assert_eq!(unsafe { config_save(std::ptr::null_mut()) }, CONFIG_ERROR);
        assert_eq!(
            // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
            unsafe { config_save_safe(std::ptr::null_mut(), c("tmp").as_ptr(), c("bak").as_ptr()) },
            CONFIG_ERROR
        );
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        unsafe { config_close(std::ptr::null_mut()) };
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        assert_eq!(unsafe { config_num_sections(std::ptr::null_mut()) }, 0);
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        assert!(unsafe { config_get_section(std::ptr::null_mut(), 0) }.is_null());
        assert!(
            // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
            unsafe { config_get_string(std::ptr::null_mut(), c("S").as_ptr(), c("K").as_ptr()) }
                .is_null()
        );
        assert_eq!(
            // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
            unsafe { config_get_int(std::ptr::null_mut(), c("S").as_ptr(), c("K").as_ptr()) },
            0
        );
        assert_eq!(
            // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
            unsafe { config_get_uint(std::ptr::null_mut(), c("S").as_ptr(), c("K").as_ptr()) },
            0
        );
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        assert!(!unsafe {
            config_get_bool(std::ptr::null_mut(), c("S").as_ptr(), c("K").as_ptr())
        });
        assert_eq!(
            // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
            unsafe { config_get_double(std::ptr::null_mut(), c("S").as_ptr(), c("K").as_ptr()) },
            0.0
        );
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        assert!(!unsafe {
            config_remove_value(std::ptr::null_mut(), c("S").as_ptr(), c("K").as_ptr())
        });
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        assert!(!unsafe {
            config_has_user_value(std::ptr::null_mut(), c("S").as_ptr(), c("K").as_ptr())
        });
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        assert!(!unsafe {
            config_has_default_value(std::ptr::null_mut(), c("S").as_ptr(), c("K").as_ptr())
        });
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe { config_open_defaults(std::ptr::null_mut(), c(f.to_str().unwrap()).as_ptr()) },
            CONFIG_ERROR
        );
        // NULL section/name: no-op / missing-value result
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        unsafe { config_set_string(h, std::ptr::null_mut(), c("K").as_ptr(), c("v").as_ptr()) };

        // a closed (dangling) handle is not in the registry: the
        // documented defensive results, no fault
        let stale: *mut c_void = 0xdeadbeef_usize as *mut c_void;
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        assert!(unsafe { config_get_string(stale, c("S").as_ptr(), c("K").as_ptr()) }.is_null());
        // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
        assert_eq!(unsafe { config_num_sections(stale) }, 0);

        // R02: EXISTING missing -> FILENOTFOUND, *config set to NULL
        let mut out: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe {
                config_open(
                    &mut out,
                    c(d.join("missing.ini").to_str().unwrap()).as_ptr(),
                    0,
                )
            },
            CONFIG_FILENOTFOUND
        );
        assert!(out.is_null());
        // R02: ALWAYS missing -> created empty
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe { config_open(&mut out, c(d.join("m2.ini").to_str().unwrap()).as_ptr(), 1) },
            CONFIG_SUCCESS
        );
        assert!(!out.is_null());
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        assert_eq!(unsafe { config_num_sections(out) }, 0);
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_close(out) };

        // R04: a memory config (no file) cannot be saved
        let mut out: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe { config_open_string(&mut out, c("[S]\nK=1\n").as_ptr()) },
            CONFIG_SUCCESS
        );
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        assert_eq!(unsafe { config_save(out) }, CONFIG_ERROR);
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_close(out) };
        std::fs::remove_dir_all(d).unwrap();
    }

    /// R10: a getter pointer is stable (same address) while the value is
    /// unchanged, and the value is refreshed after a change; removal and
    /// close end the pointer's life. Runs in debug and release (the
    /// properties bridge's pointer-stability discipline).
    #[test]
    fn string_pointer_stability() {
        let mut out: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe { config_open_string(&mut out, c("[S]\nK=v1\nB=x\n").as_ptr()) },
            CONFIG_SUCCESS
        );
        let s = c("S");
        let k = c("K");
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let p1 = unsafe { config_get_string(out, s.as_ptr(), k.as_ptr()) };
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let p2 = unsafe { config_get_string(out, s.as_ptr(), k.as_ptr()) };
        assert!(!p1.is_null());
        assert_eq!(p1, p2, "unchanged value -> same pointer");
        // SAFETY: p1 is a live slot (checked above).
        assert_eq!(unsafe { CStr::from_ptr(p1) }.to_str().unwrap(), "v1");
        // a change refreshes the slot (new text; the old pointer is stale
        // from the set call, C behaviour — only the text is asserted)
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_set_string(out, s.as_ptr(), k.as_ptr(), c("v2").as_ptr()) };
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let p3 = unsafe { config_get_string(out, s.as_ptr(), k.as_ptr()) };
        assert!(!p3.is_null());
        // SAFETY: p3 is a live slot (checked above).
        assert_eq!(unsafe { CStr::from_ptr(p3) }.to_str().unwrap(), "v2");
        // a missing key -> NULL (and stays NULL while missing)
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        assert!(unsafe { config_get_string(out, s.as_ptr(), c("NOPE").as_ptr()) }.is_null());
        // removal ends the pointer's life: NULL afterwards
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        assert!(unsafe { config_remove_value(out, s.as_ptr(), k.as_ptr()) });
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        assert!(unsafe { config_get_string(out, s.as_ptr(), k.as_ptr()) }.is_null());
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_close(out) };
    }

    /// R10 defaults slots are independent of the user slots, and R06
    /// section-name pointers are stable for the config's life.
    #[test]
    fn default_and_section_pointer_stability() {
        let mut out: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe { config_open_string(&mut out, c("[A]\nU=u1\n").as_ptr()) },
            CONFIG_SUCCESS
        );
        let s = c("A");
        // R09: set_default without a user value creates one; with a user
        // value the default is separate
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_set_default_string(out, s.as_ptr(), c("U").as_ptr(), c("d1").as_ptr()) };
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_set_default_string(out, s.as_ptr(), c("D").as_ptr(), c("d2").as_ptr()) };
        let u = c("U");
        let d = c("D");
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let pu = unsafe { config_get_string(out, s.as_ptr(), u.as_ptr()) };
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let pd = unsafe { config_get_string(out, s.as_ptr(), d.as_ptr()) };
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let pd2 = unsafe { config_get_string(out, s.as_ptr(), d.as_ptr()) };
        assert_eq!(pd, pd2);
        // SAFETY: live slots (checked below via !is_null).
        let pu_t = unsafe { CStr::from_ptr(pu) }.to_str().unwrap().to_string();
        // SAFETY: a live NUL-terminated slot (checked non-NULL above).
        let pd_t = unsafe { CStr::from_ptr(pd) }.to_str().unwrap().to_string();
        assert_eq!((pu_t.as_str(), pd_t.as_str()), ("u1", "d2"));
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let pdu = unsafe { config_get_default_string(out, s.as_ptr(), u.as_ptr()) };
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let pdd = unsafe { config_get_default_string(out, s.as_ptr(), d.as_ptr()) };
        assert!(!pdu.is_null() && !pdd.is_null());
        // SAFETY: live slots (checked above).
        assert_ne!(pdu, pd, "user and default are different slots");
        assert_eq!(
            (
                // SAFETY: a live NUL-terminated slot (checked non-NULL above).
                unsafe { CStr::from_ptr(pdu) }.to_str().unwrap(),
                // SAFETY: a live NUL-terminated slot (checked non-NULL above).
                unsafe { CStr::from_ptr(pdd) }.to_str().unwrap()
            ),
            ("d1", "d2")
        );
        // R06: section names are stable
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let s0a = unsafe { config_get_section(out, 0) };
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let s0b = unsafe { config_get_section(out, 0) };
        assert!(!s0a.is_null());
        assert_eq!(s0a, s0b);
        // SAFETY: live slot (checked above).
        assert_eq!(unsafe { CStr::from_ptr(s0a) }.to_str().unwrap(), "A");
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_set_string(out, c("B").as_ptr(), c("y").as_ptr(), c("2").as_ptr()) };
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let s1 = unsafe { config_get_section(out, 1) };
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        let s0c = unsafe { config_get_section(out, 0) };
        assert_eq!(s0c, s0a, "adding a section does not move the others");
        // SAFETY: live slot (checked above).
        assert_eq!(unsafe { CStr::from_ptr(s1) }.to_str().unwrap(), "B");
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        assert!(unsafe { config_get_section(out, 99) }.is_null());
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_close(out) };
    }

    /// R05: NULL/empty `temp_ext` -> CONFIG_ERROR + the C error log
    /// (the vector-pinned line); the FILENOTFOUND path logs the failed
    /// temp write.
    #[test]
    #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
    fn save_safe_error_logs() {
        let _lock = crate::LOG_HANDLER_LOCK.lock().unwrap();
        // SAFETY: the C log-handler setter; `log_test_cap_store` is a valid C function pointer for the process lifetime (test).
        unsafe {
            base_set_log_handler(Some(log_test_cap_store as LogHandler), std::ptr::null_mut())
        };
        let d = dir("logs");
        let f = d.join("a.ini");
        let mut out: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe { config_open(&mut out, c(f.to_str().unwrap()).as_ptr(), 1) },
            CONFIG_SUCCESS
        );
        assert_eq!(
            // SAFETY: NULL/stale arguments — the documented defensive cases (the C reference would dereference them).
            unsafe { config_save_safe(out, std::ptr::null_mut(), c("bak").as_ptr()) },
            CONFIG_ERROR
        );
        let (lvl, msg) = last_log();
        assert_eq!(lvl, LOG_ERROR);
        assert_eq!(
            msg,
            "config_save_safe: invalid temporary extension specified"
        );
        assert_eq!(
            // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
            unsafe { config_save_safe(out, c("").as_ptr(), c("bak").as_ptr()) },
            CONFIG_ERROR
        );
        let (_lvl, msg) = last_log();
        assert_eq!(
            msg,
            "config_save_safe: invalid temporary extension specified"
        );
        // a good save_safe first (temp -> target, target -> backup);
        // the config must be non-empty (Q-2: saving an empty config fails)
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_set_string(out, c("S").as_ptr(), c("K").as_ptr(), c("v").as_ptr()) };
        assert_eq!(
            // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
            unsafe { config_save_safe(out, c("tmp").as_ptr(), c("bak").as_ptr()) },
            CONFIG_SUCCESS
        );
        // FILENOTFOUND: the temp path's parent (the whole dir) is gone
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(
            // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
            unsafe { config_save_safe(out, c("tmp").as_ptr(), c("bak").as_ptr()) },
            CONFIG_FILENOTFOUND
        );
        let (lvl, msg) = last_log();
        assert_eq!(lvl, LOG_ERROR);
        assert_eq!(
            msg,
            format!(
                "config_save_safe: failed to write to {}",
                d.join("a.ini.tmp").display()
            )
        );
        // SAFETY: the C log-handler reset (the documented NULL no-op case).
        unsafe {
            base_set_log_handler(None, std::ptr::null_mut());
        }
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_close(out) };
    }

    /// R05 through the bridge: temp written, target -> backup, temp ->
    /// target; the temp file is gone afterwards (the crate's
    /// `os_safe_replace` does the renames; the bridge only routes).
    #[test]
    #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
    fn save_safe_routes_through_the_crate() {
        let d = dir("savesafe");
        let f = d.join("app.ini");
        std::fs::write(&f, "previous\n").unwrap();
        let mut out: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe { config_open(&mut out, c(f.to_str().unwrap()).as_ptr(), 0) },
            CONFIG_SUCCESS
        );
        let s = c("A");
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_set_string(out, s.as_ptr(), c("k").as_ptr(), c("v2").as_ptr()) };
        assert_eq!(
            // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
            unsafe { config_save_safe(out, c("tmp").as_ptr(), c("bak").as_ptr()) },
            CONFIG_SUCCESS
        );
        // the crate writes a UTF-8 BOM ahead of the content on Windows
        // (spec §4.2, C parity) — the backup below is a raw rename and
        // keeps the bytes the test wrote
        let bom: &[u8] = if cfg!(windows) { b"\xEF\xBB\xBF" } else { b"" };
        assert_eq!(
            read_file(&f),
            Some(bom.iter().chain(b"[A]\nk=v2\n").copied().collect()),
            "target holds the new content"
        );
        assert_eq!(
            read_file(&d.join("app.ini.bak")),
            Some(b"previous\n".to_vec()),
            "backup holds the previous content"
        );
        assert!(
            !d.join("app.ini.tmp").exists(),
            "the temp file is gone after the swap"
        );
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_close(out) };
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Bug review round 1: a read-only target directory (EACCES, not
    /// ENOENT) is a failed temp open -> `CONFIG_FILENOTFOUND` + the
    /// R05 log (C parity; the bridge logs on FILENOTFOUND, so the rc
    /// and the log line both follow the crate's mapping).
    #[test]
    #[cfg(unix)] // chmod-based: the host is POSIX and the tests run unprivileged
    #[cfg_attr(miri, ignore)] // file system access (Miri isolation)
    fn save_safe_read_only_dir_maps_filenotfound_and_logs() {
        use std::os::unix::fs::PermissionsExt;
        let _lock = crate::LOG_HANDLER_LOCK.lock().unwrap();
        // SAFETY: the C log-handler setter; `log_test_cap_store` is a valid C function pointer for the process lifetime (test).
        unsafe {
            base_set_log_handler(Some(log_test_cap_store as LogHandler), std::ptr::null_mut())
        };
        let d = dir("rodir");
        let f = d.join("a.ini");
        let mut out: *mut c_void = std::ptr::null_mut();
        assert_eq!(
            // SAFETY: the pointer arguments are valid for the call (live NUL-terminated C strings, or an initialized out pointer).
            unsafe { config_open(&mut out, c(f.to_str().unwrap()).as_ptr(), 1) },
            CONFIG_SUCCESS
        );
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_set_string(out, c("S").as_ptr(), c("K").as_ptr(), c("v").as_ptr()) };
        // EACCES, not ENOENT: the target directory is read-only
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert_eq!(
            // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
            unsafe { config_save_safe(out, c("tmp").as_ptr(), c("bak").as_ptr()) },
            CONFIG_FILENOTFOUND
        );
        let (lvl, msg) = last_log();
        assert_eq!(lvl, LOG_ERROR);
        assert_eq!(
            msg,
            format!(
                "config_save_safe: failed to write to {}",
                d.join("a.ini.tmp").display()
            )
        );
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: the C log-handler reset (the documented NULL no-op case).
        unsafe {
            base_set_log_handler(None, std::ptr::null_mut());
        }
        // SAFETY: the handle is live for the call (created/opened above and not closed); the string arguments are live NUL-terminated.
        unsafe { config_close(out) };
        std::fs::remove_dir_all(d).unwrap();
    }
}
