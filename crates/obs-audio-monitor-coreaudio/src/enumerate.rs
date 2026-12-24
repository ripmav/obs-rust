//! Device enumeration + availability + the `devices_match` resolvers
//! (S-065-R17…R23): the port of `coreaudio-enum-devices.c` (226 lines) +
//! `coreaudio-monitoring-available.c` (6 lines).
//!
//! The enumeration is synchronous — the caller's callback runs inside
//! [`enum_devices`] (no run-loop hand-off), so the callback is passed
//! through as-is.

use std::os::raw::c_void;

use obs_audio_monitor::DeviceEnumFn;

use crate::device;
use crate::ffi;
use crate::log;

/// The C `__FUNCTION__` names of the logged call sites (mac-helpers.h's
/// `success` macro / the explicit `blog`s) — pinned as constants so the
/// log lines stay byte-exact (S-065 §4.6-style pinning).
const FUNC_ENUM_DEVICE: &str = "obs_enum_audio_monitoring_device";
const FUNC_ENUM_DEVICES: &str = "enum_audio_devices";
// The `success(stat, "AudioObjectGetPropertyData")` sites (R21 :120, R23
// :212): mac-helpers.h's macro expands `__FUNCTION__` — the func field is
// the **enclosing** function name, the call name is the second `%s`.
const FUNC_GET_DEFAULT_ID: &str = "get_default_id";
const FUNC_GET_DESKTOP_DEFAULT_ID: &str = "get_desktop_default_id";

/// C `obs_audio_monitoring_available`
/// (coreaudio-monitoring-available.c, S-065-R17): `true`.
pub(crate) fn is_available() -> bool {
    true
}

/// C `obs_enum_audio_monitoring_device` (S-065-R18): one device → the
/// callback. The output-capability gate (`kAudioDevicePropertyStreams`,
/// scope Output) is queried but its result **not** checked — a failed
/// query leaves size 0; `!allow_inputs && size == 0` skips the device
/// (no log). Then the UID + name CFStrings (each failure: the `success`
/// warn, then skip), the UTF-8 conversions (each failure: `failed to
/// convert name` / `failed to convert uid`, then skip) and `cb(data,
/// name, uid)` — a `false` return stops the enumeration.
///
/// NOTE (the C's own shape, kept): the property address is initialised
/// with scope **Output** and only `mSelector` changes for the UID/name
/// queries — they run against the Output scope (the C's `addr` reuse).
fn enum_device(cb: &mut DeviceEnumFn<'_>, id: ffi::AudioDeviceID, allow_inputs: bool) -> bool {
    // R18 step 1: the output-capability gate (result unchecked).
    let mut size: u32 = 0;
    let addr = ffi::AudioObjectPropertyAddress {
        m_selector: ffi::K_AUDIO_DEVICE_PROPERTY_STREAMS,
        m_scope: ffi::K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
        m_element: ffi::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    // SAFETY: `addr` is valid storage; `size` is valid out storage; the
    // qualifiers are 0/NULL (the C's). The result is intentionally
    // ignored (S-065-R18 step 1: "the property query result is not
    // checked").
    let _ =
        unsafe { ffi::AudioObjectGetPropertyDataSize(id, &addr, 0, std::ptr::null(), &mut size) };
    if !allow_inputs && size == 0 {
        return true;
    }

    // R18 steps 2/3: the UID + name CFStrings.
    let mut cf_uid: ffi::CFStringRef = std::ptr::null();
    let mut cf_name: ffi::CFStringRef = std::ptr::null();
    let mut data_size = std::mem::size_of::<ffi::CFStringRef>() as u32;
    let mut addr = addr;
    addr.m_selector = ffi::K_AUDIO_DEVICE_PROPERTY_DEVICE_UID;
    // SAFETY: `addr` valid; `cf_uid` is valid CFStringRef storage; the
    // size is `sizeof(CFStringRef)` (the C's); no qualifiers.
    let stat = unsafe {
        ffi::AudioObjectGetPropertyData(
            id,
            &addr,
            0,
            std::ptr::null(),
            &mut data_size,
            &mut cf_uid as *mut ffi::CFStringRef as *mut c_void,
        )
    };
    if stat != ffi::NO_ERR {
        log::warn(&log::failure_line(
            FUNC_ENUM_DEVICE,
            "get audio device UID",
            stat,
        ));
        return true;
    }
    data_size = std::mem::size_of::<ffi::CFStringRef>() as u32;
    addr.m_selector = ffi::K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CFSTRING;
    // SAFETY: as above, for the name property + `cf_name`.
    let stat = unsafe {
        ffi::AudioObjectGetPropertyData(
            id,
            &addr,
            0,
            std::ptr::null(),
            &mut data_size,
            &mut cf_name as *mut ffi::CFStringRef as *mut c_void,
        )
    };
    if stat != ffi::NO_ERR {
        log::warn(&log::failure_line(
            FUNC_ENUM_DEVICE,
            "get audio device name",
            stat,
        ));
        // SAFETY: `cf_uid` is a live CF object (the query succeeded);
        // CFRelease drops this backend's one reference (the C's `fail:`
        // tail releases both).
        unsafe { ffi::CFRelease(cf_uid) };
        return true;
    }

    // R18 step 4: the UTF-8 conversions (cfstr_copy_cstr,
    // libobs/util/apple/cfstring-utils.h — not in scope's file list; the
    // port's [`cfstr_copy_cstr`] keeps its observable contract: a NUL-
    // terminated UTF-8 C string or NULL).
    let cont = match cfstr_copy_cstr(cf_name) {
        Some(name) => match cfstr_copy_cstr(cf_uid) {
            Some(uid) => {
                // R18 step 5: `cb(data, name, uid)` — a false return
                // stops the enumeration.
                cb(&name, &uid)
            }
            None => {
                log::warn(&log::plain_line(FUNC_ENUM_DEVICE, "failed to convert uid"));
                true
            }
        },
        None => {
            log::warn(&log::plain_line(FUNC_ENUM_DEVICE, "failed to convert name"));
            true
        }
    };

    // SAFETY: both CFStrings are live (or NULL — CFRelease(NULL) traps,
    // so only non-NULL is released; the C's `if (cf_...)` guards).
    unsafe {
        if !cf_name.is_null() {
            ffi::CFRelease(cf_name);
        }
        if !cf_uid.is_null() {
            ffi::CFRelease(cf_uid);
        }
    }
    cont
}

/// The port of C `cfstr_copy_cstr` (libobs/util/apple/cfstring-utils.h —
/// outside this subtask's file list): the CFString as an owned UTF-8
/// [`String`], or `None` on failure (the C's NULL — the callers log
/// `failed to convert …`). The length-query + sized `CFStringGetCString`
/// shape keeps the observable contract (a NUL-terminated UTF-8 C string;
/// NUL-truncation included).
fn cfstr_copy_cstr(cf: ffi::CFStringRef) -> Option<String> {
    // SAFETY: `cf` is a live CFStringRef (the caller's invariant — the
    // property query just succeeded).
    let len = unsafe { ffi::CFStringGetLength(cf) };
    if len < 0 {
        return None;
    }
    // The C allocates `length + 1` bytes for the NUL; the port a
    // `len + 1`-byte i8 buffer.
    let mut buf = vec![0i8; len as usize + 1];
    // SAFETY: `buf` is valid `len + 1` storage; the encoding is
    // `kCFStringEncodingUTF8` (the C's).
    let ok = unsafe {
        ffi::CFStringGetCString(
            cf,
            buf.as_mut_ptr(),
            len + 1,
            ffi::K_CF_STRING_ENCODING_UTF8,
        )
    };
    if ok == 0 {
        return None;
    }
    // SAFETY: CFStringGetCString NUL-terminated the buffer within its
    // size; read up to the first NUL.
    let mut out = Vec::new();
    let mut i = 0isize;
    while i < len + 1 && buf[i as usize] != 0 {
        out.push(buf[i as usize] as u8);
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// C `enum_audio_devices` (S-065-R19): the device ids of
/// `kAudioHardwarePropertyDevices` (system order) → per-device
/// [`enum_device`]; a `false` [`enum_device`] return stops. The size
/// query failure logs `get data size` + returns; the data fetch failure
/// logs `get data` (the C still frees the malloc — the port's `Vec`
/// drops itself).
fn enum_audio_devices(allow_inputs: bool, cb: &mut DeviceEnumFn<'_>) {
    let addr = ffi::AudioObjectPropertyAddress {
        m_selector: ffi::K_AUDIO_HARDWARE_PROPERTY_DEVICES,
        m_scope: ffi::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        m_element: ffi::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut size: u32 = 0;
    // SAFETY: `addr` valid; `size` valid out storage; no qualifiers.
    let stat = unsafe {
        ffi::AudioObjectGetPropertyDataSize(
            ffi::K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
        )
    };
    if stat != ffi::NO_ERR {
        log::warn(&log::failure_line(FUNC_ENUM_DEVICES, "get data size", stat));
        return;
    }
    let count = (size / std::mem::size_of::<ffi::AudioDeviceID>() as u32) as usize;
    let mut ids = vec![0u32; count];
    // SAFETY: `ids` holds `count` × `AudioDeviceID` (the C's
    // `malloc(size)`); `size` is the in/out byte count (the C's).
    let stat = unsafe {
        ffi::AudioObjectGetPropertyData(
            ffi::K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            ids.as_mut_ptr().cast::<c_void>(),
        )
    };
    if stat == ffi::NO_ERR {
        for &id in &ids {
            if !enum_device(cb, id, allow_inputs) {
                break;
            }
        }
    } else {
        log::warn(&log::failure_line(FUNC_ENUM_DEVICES, "get data", stat));
    }
}

/// C `obs_enum_audio_monitoring_devices` (S-065-R20): render-capable
/// devices only (`allow_inputs = false`), in system order.
pub(crate) fn enum_devices(mut cb: DeviceEnumFn<'_>) {
    enum_audio_devices(false, &mut cb);
}

/// C `get_default_id` (S-065-R21): the default output device's uid —
/// `kAudioHardwarePropertyDefaultOutputDevice` → the device id → its uid
/// via [`enum_device`] with `allow_inputs = true` (the C's
/// `alloc_default_id` stops after the first). Failure/no match: the empty
/// string (C's `bzalloc(1)`).
pub(crate) fn get_default_id() -> String {
    let addr = ffi::AudioObjectPropertyAddress {
        m_selector: ffi::K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
        m_scope: ffi::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        m_element: ffi::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut id: ffi::AudioDeviceID = 0;
    let mut size = std::mem::size_of::<ffi::AudioDeviceID>() as u32;
    // SAFETY: `addr` valid; `id`/`size` valid storage; no qualifiers.
    let stat = unsafe {
        ffi::AudioObjectGetPropertyData(
            ffi::K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            &mut id as *mut ffi::AudioDeviceID as *mut c_void,
        )
    };
    if stat == ffi::NO_ERR {
        let mut found: Option<String> = None;
        let mut cb: DeviceEnumFn<'_> = &mut |_name: &str, uid: &str| {
            found = Some(uid.to_owned());
            false
        };
        enum_device(&mut cb, id, true);
        if let Some(uid) = found {
            return uid;
        }
    } else {
        log::warn(&log::failure_line(
            FUNC_GET_DEFAULT_ID,
            "AudioObjectGetPropertyData",
            stat,
        ));
    }
    String::new()
}

/// C `devices_match` (S-065-R22): the name-based id matching — the pure
/// rules in [`device::devices_match`] (Q-5: match by **name**, the
/// `"default"` resolution via [`get_default_id`]); the name lookup
/// enumerates **all** devices (`allow_inputs = true`) and captures the
/// name of the first device whose uid equals the id (the C's
/// `enum_device_name`).
pub(crate) fn devices_match(id1: Option<&str>, id2: Option<&str>) -> bool {
    device::devices_match(id1, id2, get_default_id, |id| {
        let mut found: Option<String> = None;
        let mut cb: DeviceEnumFn<'_> = &mut |name: &str, uid: &str| {
            if uid == id {
                found = Some(name.to_owned());
                return false;
            }
            true
        };
        enum_audio_devices(true, &mut cb);
        found
    })
}

/// C `get_desktop_default_id` (S-065-R23 — the Apple-only extra export
/// `obs_source_audio_output_capture_device_changed` calls): the
/// **system** default output device (`kAudioHardwarePropertyDefaultSystemOutputDevice`,
/// note: System, not Output) resolved with `allow_inputs = false`; if the
/// resolved uid is an "input" ([`device::device_is_input`]), the **first**
/// device in system order whose uid contains a virtual substring wins
/// (Q-6). Failure/no match: the empty string. The uid collection is eager
/// (the C's `enum_audio_devices` stops at the first match; the result is
/// identical — the enumeration order is the same).
pub fn get_desktop_default_id() -> String {
    let addr = ffi::AudioObjectPropertyAddress {
        m_selector: ffi::K_AUDIO_HARDWARE_PROPERTY_DEFAULT_SYSTEM_OUTPUT_DEVICE,
        m_scope: ffi::K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
        m_element: ffi::K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
    };
    let mut id: ffi::AudioDeviceID = 0;
    let mut size = std::mem::size_of::<ffi::AudioDeviceID>() as u32;
    // SAFETY: `addr` valid; `id`/`size` valid storage; no qualifiers.
    let stat = unsafe {
        ffi::AudioObjectGetPropertyData(
            ffi::K_AUDIO_OBJECT_SYSTEM_OBJECT,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            &mut id as *mut ffi::AudioDeviceID as *mut c_void,
        )
    };
    if stat != ffi::NO_ERR {
        log::warn(&log::failure_line(
            FUNC_GET_DESKTOP_DEFAULT_ID,
            "AudioObjectGetPropertyData",
            stat,
        ));
        return String::new();
    }
    let mut resolved: Option<String> = None;
    let mut cb: DeviceEnumFn<'_> = &mut |_name: &str, uid: &str| {
        resolved = Some(uid.to_owned());
        false
    };
    enum_device(&mut cb, id, false);
    // The fallback list: every device's uid (render-capable order —
    // `allow_inputs = false`, as the C's `find_loopback_cb` enumeration).
    let mut devices: Vec<String> = Vec::new();
    let mut cb: DeviceEnumFn<'_> = &mut |_name: &str, uid: &str| {
        devices.push(uid.to_owned());
        true
    };
    enum_audio_devices(false, &mut cb);
    device::desktop_default_id(resolved.as_deref(), devices.iter().map(String::as_str))
}
