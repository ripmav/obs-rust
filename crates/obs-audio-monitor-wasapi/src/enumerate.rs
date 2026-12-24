//! Device enumeration + availability + the `devices_match` resolver
//! (S-065-R02…R06): the port of `wasapi-enum-devices.c` (174 lines) +
//! `wasapi-monitoring-available.c` (6 lines).
//!
//! The enumeration is synchronous — the caller's callback runs inside
//! [`enum_devices`] (no libpulse-style mainloop hand-off), so the callback
//! is passed through as-is (no raw-pointer state dance).

use std::os::raw::c_void;

use obs_audio_monitor::DeviceEnumFn;

use crate::device;
use crate::ffi;

/// C `obs_audio_monitoring_available` (S-065-R02): `true`.
pub(crate) fn is_available() -> bool {
    true
}

/// C `obs_enum_audio_monitoring_devices` (S-065-R03): the active render
/// endpoints, in system order, as `(friendly name, id)` pairs.
///
/// `CoCreateInstance` / `EnumAudioEndpoints` / `GetCount` failures: return,
/// **no log** (R03). Per-device COM failures are skipped silently (R04 —
/// [`get_device_info`] returns `true`). A `false` callback return stops the
/// delivery (the remaining devices are not delivered).
pub(crate) fn enum_devices(mut cb: DeviceEnumFn<'_>) {
    // R03: CoCreateInstance the enumerator.
    let mut enumerator: *mut c_void = std::ptr::null_mut();
    // SAFETY: `enumerator` is valid out-param storage; the GUIDs are the
    // C's (wasapi-output.c's ACTUALLY_DEFINE_GUID).
    let hr = unsafe {
        ffi::CoCreateInstance(
            &ffi::CLSID_MMDEVICEENUMERATOR,
            std::ptr::null_mut(),
            ffi::CLSCTX_ALL,
            &ffi::IID_IMMDEVICEENUMERATOR,
            &mut enumerator,
        )
    };
    if ffi::failed(hr) {
        return;
    }
    // SAFETY: CoCreateInstance succeeded — `enumerator` is a live
    // IMMDeviceEnumerator (one reference, released below).
    let collection = match unsafe {
        ffi::enum_audio_endpoints(enumerator, ffi::E_RENDER, ffi::DEVICE_STATE_ACTIVE)
    } {
        Ok(collection) => collection,
        Err(_) => {
            // SAFETY: `enumerator` is live (just created).
            unsafe { ffi::release(enumerator) };
            return;
        }
    };
    // SAFETY: `enum_audio_endpoints` succeeded — `collection` is a live
    // IMMDeviceCollection (one reference, released below).
    if let Ok(count) = unsafe { ffi::get_count(collection) } {
        for i in 0..count {
            if !get_device_info(&mut cb, collection, i) {
                break;
            }
        }
    }
    // SAFETY: both objects are live (one reference each).
    unsafe {
        ffi::release(collection);
        ffi::release(enumerator);
    }
}

/// C `get_device_info` (S-065-R04): one device's id + friendly name → the
/// callback. Any `FAILED(hr)` at the four steps (`Item` / `GetId` /
/// `OpenPropertyStore` / `GetValue`): release what was acquired and
/// **continue with the next index** (no log, no callback — the return is
/// `true`, the C's `cont` staying set). On success: the id + friendly name
/// are converted to UTF-8 and `cb` is called with `(name, id)`; the variant
/// is cleared and the objects released afterwards (the C's `fail:` tail —
/// every path reaches it).
fn get_device_info(cb: &mut DeviceEnumFn<'_>, collection: *mut c_void, idx: u32) -> bool {
    // SAFETY: `collection` is live (the caller's invariant); the out-param
    // is valid storage.
    let Ok(device) = (unsafe { ffi::item(collection, idx) }) else {
        return true;
    };
    // SAFETY: `item` succeeded — `device` is a live IMMDevice (one
    // reference; released on every path below).
    let w_id = match unsafe { ffi::get_id(device) } {
        Ok(w_id) => w_id,
        Err(_) => {
            // SAFETY: `device` is live (one reference).
            unsafe { ffi::release(device) };
            return true;
        }
    };
    // SAFETY: `device` is live; the out-param is valid storage.
    let Ok(store) = (unsafe { ffi::open_property_store(device, ffi::STGM_READ) }) else {
        // SAFETY: `device` is live; `w_id` was CoTaskMem-allocated by
        // GetId (one allocation).
        unsafe {
            ffi::CoTaskMemFree(w_id.cast());
            ffi::release(device);
        }
        return true;
    };
    // SAFETY: `open_property_store` succeeded — `store` is a live
    // IPropertyStore (one reference; released on every path below).
    let mut name_var = ffi::PropVariant::ZEROED;
    // C: PropVariantInit(&name_var) — now a SAFE Rust inline (PropVariantInit
    // is a header inline, not an ole32 export — see [`ffi::prop_variant_init`]);
    // it writes `vt` (offset 0), the SDK inline's whole job. `name_var` is
    // valid PROPVARIANT storage (the faithful 24-byte mirror — see
    // [`ffi::PropVariant`]).
    ffi::prop_variant_init(&mut name_var);
    // SAFETY: `store` is a live IPropertyStore (just opened); `key` is the
    // C's PKEY (a static); `name_var` is the initialised storage above.
    if unsafe { ffi::get_value(store, &ffi::PKEY_DEVICE_FRIENDLYNAME, &mut name_var) }.is_err() {
        // C: goto fail — the PropVariantClear is not reached (the variant
        // is VT_EMPTY after PropVariantInit; clearing would be a no-op).
        // SAFETY: all three objects/allocations are live (one reference
        // each / one allocation).
        unsafe {
            ffi::release(store);
            ffi::release(device);
            ffi::CoTaskMemFree(w_id.cast());
        }
        return true;
    }
    // C: os_wcs_to_utf8 both (512-byte buffers, NUL-truncated at 511 — the
    // port converts without the truncation; see [`wcs_to_utf8`]).
    let utf8_id = wcs_to_utf8(w_id);
    // SAFETY: `GetValue` succeeded with VT_LPWSTR — `name_var.pwsz()` is a
    // live NUL-terminated UTF-16 string owned by the variant (the deref
    // happens inside [`wcs_to_utf8`], whose SAFETY covers it).
    let utf8_name = wcs_to_utf8(name_var.pwsz());
    // C: cont = cb(data, utf8_name, utf8_id); PropVariantClear.
    let cont = cb(&utf8_name, &utf8_id);
    // SAFETY: `name_var` holds the variant GetValue wrote (VT_LPWSTR).
    let _ = unsafe { ffi::PropVariantClear(&mut name_var) };
    // SAFETY: all three objects/allocations are live (one reference each /
    // one allocation).
    unsafe {
        ffi::release(store);
        ffi::release(device);
        ffi::CoTaskMemFree(w_id.cast());
    }
    cont
}

/// C `get_default_id` (S-065-R05): the current default render endpoint's
/// id (`GetDefaultAudioEndpoint(eRender, eConsole)` → `GetId` → UTF-8).
/// Any failure: `""` (C: `*id = bzalloc(1)`).
pub(crate) fn get_default_id() -> String {
    let mut enumerator: *mut c_void = std::ptr::null_mut();
    // SAFETY: `enumerator` is valid out-param storage; the GUIDs are the
    // C's.
    let hr = unsafe {
        ffi::CoCreateInstance(
            &ffi::CLSID_MMDEVICEENUMERATOR,
            std::ptr::null_mut(),
            ffi::CLSCTX_ALL,
            &ffi::IID_IMMDEVICEENUMERATOR,
            &mut enumerator,
        )
    };
    if ffi::failed(hr) {
        return String::new();
    }
    // SAFETY: CoCreateInstance succeeded — `enumerator` is live.
    let device =
        match unsafe { ffi::get_default_audio_endpoint(enumerator, ffi::E_RENDER, ffi::E_CONSOLE) }
        {
            Ok(device) => device,
            Err(_) => {
                // SAFETY: `enumerator` is live.
                unsafe { ffi::release(enumerator) };
                return String::new();
            }
        };
    // SAFETY: `get_default_audio_endpoint` succeeded — `device` is a live
    // IMMDevice.
    let id = match unsafe { ffi::get_id(device) } {
        Ok(w_id) => {
            // SAFETY: `get_id` succeeded — `w_id` is a CoTaskMem-allocated
            // NUL-terminated UTF-16 string (the deref happens inside
            // [`wcs_to_utf8`], whose SAFETY covers it).
            let id = wcs_to_utf8(w_id);
            // SAFETY: `w_id` was CoTaskMem-allocated (one allocation).
            unsafe { ffi::CoTaskMemFree(w_id.cast()) };
            id
        }
        Err(_) => String::new(),
    };
    // SAFETY: both objects are live (one reference each).
    unsafe {
        ffi::release(device);
        ffi::release(enumerator);
    }
    id
}

/// C `devices_match` (S-065-R06): the pure resolution rules
/// ([`device::devices_match`]) with the WASAPI default-endpoint resolver
/// ([`get_default_id`], R05). No `.monitor` suffix (unlike PulseAudio —
/// the WASAPI endpoint is the render endpoint itself).
pub(crate) fn devices_match(id1: Option<&str>, id2: Option<&str>) -> bool {
    device::devices_match(id1, id2, get_default_id)
}

/// A NUL-terminated UTF-16 string (a COM `GetId` / `PROPVARIANT` result)
/// as `String`.
///
/// The C reference runs these through `os_wcs_to_utf8` (S-023 — the
/// 512-byte NUL-truncated buffer, `WideCharToMultiByte` on Windows); the
/// port uses the stdlib UTF-16 decoder — device ids and friendly names are
/// valid UTF-16 in practice; invalid surrogates render as U+FFFD (the C's
/// conversion-error policy differs — documented deviation, unreachable for
/// engine-supplied ids and COM-supplied strings). A NULL pointer yields the
/// empty string (defensive — the C call sites never pass NULL).
pub(crate) fn wcs_to_utf8(wide: *const u16) -> String {
    if wide.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    // SAFETY: `wide` is a NUL-terminated UTF-16 string (the caller's
    // invariant — a COM GetId/PROPVARIANT result); the scan stops at the
    // first NUL unit.
    unsafe {
        while *wide.add(len) != 0 {
            len += 1;
        }
        let units = std::slice::from_raw_parts(wide, len);
        String::from_utf16_lossy(units)
    }
}
