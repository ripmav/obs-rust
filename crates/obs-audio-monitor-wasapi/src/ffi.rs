//! Raw COM FFI for the WASAPI monitoring backend (S-065 §4) — hand-written
//! vtable declarations against the Windows COM interfaces the C reference
//! uses, **no `windows` crate** (ADR 0005 rule 4: stdlib first; the
//! orchestrator's design note: raw vtable FFI over `extern "system"` decls).
//!
//! ADR 0005 rule 1: this is a platform audio crate (WASAPI) — `unsafe` is
//! allowed here; every `unsafe` block carries a SAFETY comment. The vtable
//! layouts mirror the IDL method order (mmdeviceapi.idl / audioclient.idl /
//! propsys.idl): each interface's methods follow IUnknown's three slots
//! (QueryInterface / AddRef / Release). Only the slots this backend calls
//! are declared — a truncated tail is never called through (the vtable
//! object in memory continues past the declared struct; reading the
//! declared prefix is in bounds for every live object).
//!
//! The C reference never calls `CoInitializeEx` — libobs does at startup
//! (`initialize_com`, obs-windows.c: `CoInitializeEx(0,
//! COINIT_APARTMENTTHREADED)`); the port mirrors that: the caller (the
//! engine port) owns COM initialization on the calling thread.
//!
//! The module is `pub` (windows-only) so the integration tests can pin the
//! vtable slot offsets with [`core::offset_of!`] (`tests/contract.rs`, the
//! bug-round-1 pin — a swapped vtable field is silent UB at runtime and the
//! compiler cannot catch it).

use std::os::raw::c_void;

/// C `HRESULT` (the C name is all-caps — kept for the 1:1 mapping; the
/// acronym spelling is the lint's only complaint).
#[allow(clippy::upper_case_acronyms)]
pub type HRESULT = i32;

/// C `FAILED(hr)` (winbase.h) — the failure test every C call site uses
/// (success is `hr >= 0`, not just `S_OK`).
pub fn failed(hr: HRESULT) -> bool {
    hr < 0
}

// ---- GUID / PROPERTYKEY ----

/// C `GUID` (guiddef.h) — the MSVC field order.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Guid {
    /// C `Data1`.
    pub data1: u32,
    /// C `Data2`.
    pub data2: u16,
    /// C `Data3`.
    pub data3: u16,
    /// C `Data4`.
    pub data4: [u8; 8],
}

impl Guid {
    /// The C `ACTUALLY_DEFINE_GUID` shape (wasapi-output.c).
    pub const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4,
        }
    }
}

/// C `CLSID_MMDeviceEnumerator` (wasapi-output.c).
pub const CLSID_MMDEVICEENUMERATOR: Guid = Guid::new(
    0xBCDE_0395,
    0xE52F,
    0x467C,
    [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
);
/// C `IID_IMMDeviceEnumerator` (wasapi-output.c).
pub const IID_IMMDEVICEENUMERATOR: Guid = Guid::new(
    0xA956_64D2,
    0x9614,
    0x4F35,
    [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
);
/// C `IID_IAudioClient` (wasapi-output.c).
pub const IID_IAUDIOCLIENT: Guid = Guid::new(
    0x1CB9_AD4C,
    0xDBFA,
    0x4C32,
    [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2],
);
/// C `IID_IAudioRenderClient` (wasapi-output.c).
pub const IID_IAUDIORENDERCLIENT: Guid = Guid::new(
    0xF294_ACFC,
    0x3146,
    0x4483,
    [0xA7, 0xBF, 0xAD, 0xDC, 0xA7, 0xC2, 0x60, 0xE2],
);

/// C `PROPERTYKEY` (propsys.h / wtypes.h) — FMTID + PID.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PropertyKey {
    /// C `fmtid`.
    pub fmtid: Guid,
    /// C `pid`.
    pub pid: u32,
}

/// C `PKEY_Device_FriendlyName` (functiondiscoverykeys_devpkey.h — the
/// wasapi-enum-devices.c MinGW branch pins the same value).
pub const PKEY_DEVICE_FRIENDLYNAME: PropertyKey = PropertyKey {
    fmtid: Guid::new(
        0xa45c_254e,
        0xdf1c,
        0x4efd,
        [0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0],
    ),
    pid: 14,
};

// ---- enums / constants ----

/// C `eRender` (mmdeviceapi.h, `enum _tagDATAFLOW`).
pub const E_RENDER: i32 = 0;
/// C `eConsole` (mmdeviceapi.h, `enum _tagROLE`).
pub const E_CONSOLE: i32 = 0;
/// C `DEVICE_STATE_ACTIVE` (mmdeviceapi.h).
pub const DEVICE_STATE_ACTIVE: u32 = 0x1;
/// C `CLSCTX_ALL` (combaseapi.h).
pub const CLSCTX_ALL: u32 = 0x17;
/// C `STGM_READ` (objbase.h).
pub const STGM_READ: u32 = 0;
/// C `AUDCLNT_SHAREMODE_SHARED` (audioclient.h).
pub const AUDCLNT_SHAREMODE_SHARED: i32 = 1;

// ---- ole32 exports ----
//
// The `#[link]` directive is REQUIRED here: the house precedent of bare
// `extern "system"` decls (obs-util/src/winapi.rs's kernel32 externs) works
// only because std itself references kernel32, so its import lib is always
// on the link line — that mechanism does NOT extend to COM import libs.
// Nothing else in the dep graph puts ole32.lib on the MSVC link line, so
// without the directive this is an LNK2019 at the first binary link (a
// P4-05 time bomb: the lib alone never links a binary). Harmless if a
// future dependency adds ole32 explicitly.
#[link(name = "ole32")]
unsafe extern "system" {
    /// C `CoCreateInstance` (combaseapi.h).
    pub fn CoCreateInstance(
        rclsid: *const Guid,
        punk_outer: *mut c_void,
        clsctx: u32,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> HRESULT;

    /// C `CoTaskMemFree` (combaseapi.h) — frees the `GetId` / `GetMixFormat`
    /// results.
    pub fn CoTaskMemFree(ptr: *mut c_void);

    /// C `PropVariantInit` (propsys.h).
    pub fn PropVariantInit(pv: *mut PropVariant);

    /// C `PropVariantClear` (propsys.h).
    pub fn PropVariantClear(pv: *mut PropVariant) -> HRESULT;
}

// ---- PROPVARIANT / WAVEFORMATEX ----

/// C `PROPVARIANT` (wtypes.h) — modelled as an opaque, 8-byte-aligned
/// buffer: the real layout's union dominates (x64: 32 bytes incl. the
/// `vt` / reserved tail; x86: 20), and the buffer is oversized for every
/// variant — only offset 0 (the union's first word — for VT_LPWSTR, the
/// NUL-terminated UTF-16 string `pwszVal`) is ever read. [`PropVariantInit`]
/// / [`PropVariantClear`] operate on the real layout through this storage.
#[repr(C, align(8))]
pub struct PropVariant {
    /// The union's first word (offset 0) — for VT_LPWSTR, the `pwszVal`
    /// string pointer.
    union_word0: u64,
    /// The remainder of the C layout (union tail + `vt` + reserved) —
    /// opaque, never interpreted.
    opaque_tail: [u64; 3],
}

impl PropVariant {
    /// Zeroed storage (C: the `PropVariantInit`'d local).
    pub const ZEROED: Self = Self {
        union_word0: 0,
        opaque_tail: [0; 3],
    };

    /// C `name_var.pwszVal` — the VT_LPWSTR string pointer (offset 0; the
    /// integer→pointer cast truncates correctly on 32-bit targets).
    pub fn pwsz(&self) -> *const u16 {
        self.union_word0 as *const u16
    }
}

/// C `WAVEFORMATEX` (mmreg.h).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct WaveFormatEx {
    /// C `wFormatTag`.
    pub w_format_tag: u16,
    /// C `nChannels`.
    pub n_channels: u16,
    /// C `nSamplesPerSec`.
    pub n_samples_per_sec: u32,
    /// C `nAvgBytesPerSec`.
    pub n_avg_bytes_per_sec: u32,
    /// C `nBlockAlign`.
    pub n_block_align: u16,
    /// C `wBitsPerSample`.
    pub w_bits_per_sample: u16,
    /// C `cbSize`.
    pub cb_size: u16,
}

/// C `WAVEFORMATEXTENSIBLE` (mmreg.h) — Q-10: the C casts `GetMixFormat`'s
/// result to this to read `dwChannelMask`; for a plain `WAVEFORMATEX` that
/// reads past the allocation. The port reads the mask only when
/// `wFormatTag == WAVE_FORMAT_EXTENSIBLE` (the documented deviation —
/// S-065 §6 Q-10; see [`crate::device::mix_format_speakers`]); the cast
/// itself is confined to that guard. `repr(C)` reproduces the C layout
/// (including the struct's tail padding) exactly.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct WaveFormatExtensible {
    /// C `Format`.
    pub format: WaveFormatEx,
    /// C `Samples.wValidBitsPerSample`.
    pub samples: u16,
    /// C `ChannelMask` (`dwChannelMask`).
    pub channel_mask: u32,
    /// C `SubFormat`.
    pub sub_format: Guid,
}

// ---- vtables ----

/// IUnknown's three slots — the vtable prefix of every COM interface.
#[repr(C)]
pub struct UnknownVtable {
    /// C `QueryInterface`.
    pub query_interface:
        unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HRESULT,
    /// C `AddRef`.
    pub add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    /// C `Release`.
    pub release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// `IMMDeviceEnumerator`'s vtable (mmdeviceapi.idl) — the three interface
/// methods this backend calls (the registration slots follow; never called).
#[repr(C)]
pub struct ImmDeviceEnumeratorVtable {
    /// IUnknown's prefix.
    pub unknown: UnknownVtable,
    /// C `GetDefaultAudioEndpoint` (slot 3).
    pub get_default_audio_endpoint:
        unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> HRESULT,
    /// C `GetDevice` (slot 4).
    pub get_device: unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> HRESULT,
    /// C `EnumAudioEndpoints` (slot 5).
    pub enum_audio_endpoints:
        unsafe extern "system" fn(*mut c_void, i32, u32, *mut *mut c_void) -> HRESULT,
}

/// `IMMDevice`'s vtable (mmdeviceapi.idl) — the three interface methods
/// this backend calls (`GetState` follows; never called).
#[repr(C)]
pub struct ImmDeviceVtable {
    /// IUnknown's prefix.
    pub unknown: UnknownVtable,
    /// C `Activate` (slot 3).
    pub activate: unsafe extern "system" fn(
        *mut c_void,
        *const Guid,
        u32,
        *const PropVariant,
        *mut *mut c_void,
    ) -> HRESULT,
    /// C `OpenPropertyStore` (slot 4).
    pub open_property_store:
        unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
    /// C `GetId` (slot 5).
    pub get_id: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HRESULT,
}

/// `IMMDeviceCollection`'s vtable (mmdeviceapi.idl) — both interface
/// methods.
#[repr(C)]
pub struct ImmDeviceCollectionVtable {
    /// IUnknown's prefix.
    pub unknown: UnknownVtable,
    /// C `GetCount` (slot 3).
    pub get_count: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    /// C `Item` (slot 4).
    pub item: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
}

/// `IAudioClient`'s vtable (audioclient.idl) — **all twelve** interface
/// methods are declared (the backend calls up to `GetService`, slot 14;
/// the slots in between must be present for the offsets to line up).
#[repr(C)]
pub struct AudioClientVtable {
    /// IUnknown's prefix.
    pub unknown: UnknownVtable,
    /// C `Initialize` (slot 3).
    pub initialize: unsafe extern "system" fn(
        *mut c_void,
        i32,
        u32,
        i64,
        i64,
        *const WaveFormatEx,
        *const Guid,
    ) -> HRESULT,
    /// C `GetBufferSize` (slot 4).
    pub get_buffer_size: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    /// C `GetStreamLatency` (slot 5).
    pub get_stream_latency: unsafe extern "system" fn(*mut c_void, *mut i64) -> HRESULT,
    /// C `GetCurrentPadding` (slot 6).
    pub get_current_padding: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    /// C `IsFormatSupported` (slot 7).
    pub is_format_supported: unsafe extern "system" fn(
        *mut c_void,
        i32,
        *const WaveFormatEx,
        *mut *mut WaveFormatEx,
    ) -> HRESULT,
    /// C `GetMixFormat` (slot 8).
    pub get_mix_format: unsafe extern "system" fn(*mut c_void, *mut *mut WaveFormatEx) -> HRESULT,
    /// C `GetDevicePeriod` (slot 9).
    pub get_device_period:
        unsafe extern "system" fn(*mut c_void, *mut i64, *mut *mut i64) -> HRESULT,
    /// C `Start` (slot 10).
    pub start: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    /// C `Stop` (slot 11).
    pub stop: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    /// C `Reset` (slot 12).
    pub reset: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    /// C `SetEventHandle` (slot 13).
    pub set_event_handle: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    /// C `GetService` (slot 14).
    pub get_service:
        unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HRESULT,
}

/// `IAudioRenderClient`'s vtable (audioclient.idl) — both interface methods.
#[repr(C)]
pub struct AudioRenderClientVtable {
    /// IUnknown's prefix.
    pub unknown: UnknownVtable,
    /// C `GetBuffer` (slot 3).
    pub get_buffer: unsafe extern "system" fn(*mut c_void, u32, *mut *mut u8) -> HRESULT,
    /// C `ReleaseBuffer` (slot 4).
    pub release_buffer: unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT,
}

/// `IPropertyStore`'s vtable (propsys.idl) — `GetValue` (the only method
/// this backend calls; the rest follow; never called).
#[repr(C)]
pub struct PropertyStoreVtable {
    /// IUnknown's prefix.
    pub unknown: UnknownVtable,
    /// C `GetValue` (slot 3).
    pub get_value:
        unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariant) -> HRESULT,
}

/// The vtable of a live COM object (every COM object's first member is its
/// vtable pointer).
///
/// # Safety
///
/// `ptr` is a live COM object whose vtable is laid out as `V` (the caller's
/// invariant — the interface the pointer came from determines `V`), and
/// the vtable outlives `'a`.
unsafe fn vtable_of<'a, V>(ptr: *mut c_void) -> &'a V {
    // SAFETY: by the caller's invariant, `ptr`'s first member is a pointer
    // to a vtable of layout `V`.
    let vtable_ptr: *const V = unsafe { *ptr.cast::<*const V>() };
    // SAFETY: the pointer read above points to a live vtable of layout `V`
    // (the object's invariant; the vtable outlives `'a`).
    unsafe { &*vtable_ptr }
}

// ---- the COM calls this backend makes ----
//
// Free functions over raw `*mut c_void` interface pointers — the C's
// `x->lpVtbl->M(x, ...)` shape, one function per call. Every pointer
// argument's liveness is the caller's invariant (stated per function).

/// C `IUnknown::Release` — the third vtable slot of every COM interface
/// (the C's `safe_release`: NULL-checked by the caller).
///
/// # Safety
///
/// `ptr` is a live COM object holding a reference to release.
pub unsafe fn release(ptr: *mut c_void) {
    // SAFETY: `ptr` is live; `release` is IUnknown's third slot (the
    // declared vtable prefix — identical for every interface).
    unsafe { (vtable_of::<UnknownVtable>(ptr).release)(ptr) };
}

/// C `IMMDeviceEnumerator::GetDefaultAudioEndpoint` (S-065-R05/R08).
///
/// Returns the `IMMDevice` pointer on success (a new reference — the
/// caller owns it).
///
/// # Safety
///
/// `enumerator` is a live `IMMDeviceEnumerator`.
pub unsafe fn get_default_audio_endpoint(
    enumerator: *mut c_void,
    data_flow: i32,
    role: i32,
) -> Result<*mut c_void, HRESULT> {
    let mut device: *mut c_void = std::ptr::null_mut();
    // SAFETY: `enumerator` is live; the slot is the IDL's first interface
    // method after IUnknown (mmdeviceapi.idl); `device` is valid out-param
    // storage; on success it holds a new COM reference.
    let hr = unsafe {
        (vtable_of::<ImmDeviceEnumeratorVtable>(enumerator).get_default_audio_endpoint)(
            enumerator,
            data_flow,
            role,
            &mut device,
        )
    };
    if failed(hr) { Err(hr) } else { Ok(device) }
}

/// C `IMMDeviceEnumerator::EnumAudioEndpoints` (S-065-R03).
///
/// Returns the `IMMDeviceCollection` pointer on success (a new reference —
/// the caller owns it).
///
/// # Safety
///
/// `enumerator` is a live `IMMDeviceEnumerator`.
pub unsafe fn enum_audio_endpoints(
    enumerator: *mut c_void,
    data_flow: i32,
    state_mask: u32,
) -> Result<*mut c_void, HRESULT> {
    let mut collection: *mut c_void = std::ptr::null_mut();
    // SAFETY: `enumerator` is live; the slot is the IDL's second interface
    // method; `collection` is valid out-param storage; on success it holds
    // a new COM reference.
    let hr = unsafe {
        (vtable_of::<ImmDeviceEnumeratorVtable>(enumerator).enum_audio_endpoints)(
            enumerator,
            data_flow,
            state_mask,
            &mut collection,
        )
    };
    if failed(hr) { Err(hr) } else { Ok(collection) }
}

/// C `IMMDeviceEnumerator::GetDevice` (S-065-R08 step 2).
///
/// Returns the `IMMDevice` pointer on success (a new reference — the
/// caller owns it).
///
/// # Safety
///
/// `enumerator` is a live `IMMDeviceEnumerator`; `id` is a valid
/// NUL-terminated UTF-16 device id, live for the call.
pub unsafe fn get_device(enumerator: *mut c_void, id: *const u16) -> Result<*mut c_void, HRESULT> {
    let mut device: *mut c_void = std::ptr::null_mut();
    // SAFETY: `enumerator` is live; the slot is the IDL's third interface
    // method; `id` is valid NUL-terminated UTF-16; `device` is valid
    // out-param storage; on success it holds a new COM reference.
    let hr = unsafe {
        (vtable_of::<ImmDeviceEnumeratorVtable>(enumerator).get_device)(enumerator, id, &mut device)
    };
    if failed(hr) { Err(hr) } else { Ok(device) }
}

/// C `IMMDevice::Activate` (S-065-R08 step 3).
///
/// Returns the activated interface pointer on success (a new reference —
/// the caller owns it; the interface is the one `iid` names).
///
/// # Safety
///
/// `device` is a live `IMMDevice`; `iid` points to a live GUID;
/// `activation_params` is NULL or a valid PROPVARIANT.
pub unsafe fn activate(
    device: *mut c_void,
    iid: *const Guid,
    clsctx: u32,
    activation_params: *const PropVariant,
) -> Result<*mut c_void, HRESULT> {
    let mut iface: *mut c_void = std::ptr::null_mut();
    // SAFETY: `device` is live; the slot is the IDL's first interface
    // method; `iid`/`activation_params` per the caller's invariant;
    // `iface` is valid out-param storage; on success it holds a new COM
    // reference.
    let hr = unsafe {
        (vtable_of::<ImmDeviceVtable>(device).activate)(
            device,
            iid,
            clsctx,
            activation_params,
            &mut iface,
        )
    };
    if failed(hr) { Err(hr) } else { Ok(iface) }
}

/// C `IMMDevice::OpenPropertyStore` (S-065-R04).
///
/// Returns the `IPropertyStore` pointer on success (a new reference — the
/// caller owns it).
///
/// # Safety
///
/// `device` is a live `IMMDevice`; `out` is valid out-param storage.
pub unsafe fn open_property_store(device: *mut c_void, stgm: u32) -> Result<*mut c_void, HRESULT> {
    let mut store: *mut c_void = std::ptr::null_mut();
    // SAFETY: `device` is live; the slot is the IDL's second interface
    // method; `store` is valid out-param storage; on success it holds a new
    // COM reference.
    let hr = unsafe {
        (vtable_of::<ImmDeviceVtable>(device).open_property_store)(device, stgm, &mut store)
    };
    if failed(hr) { Err(hr) } else { Ok(store) }
}

/// C `IMMDevice::GetId` (S-065-R04/R05).
///
/// Returns the CoTaskMem-allocated device id (NUL-terminated UTF-16) on
/// success — the caller frees it with [`CoTaskMemFree`].
///
/// # Safety
///
/// `device` is a live `IMMDevice`.
pub unsafe fn get_id(device: *mut c_void) -> Result<*mut u16, HRESULT> {
    let mut w_id: *mut u16 = std::ptr::null_mut();
    // SAFETY: `device` is live; the slot is the IDL's third interface
    // method; `w_id` is valid out-param storage; on success it holds a
    // CoTaskMem-allocated string (the caller frees it).
    let hr = unsafe { (vtable_of::<ImmDeviceVtable>(device).get_id)(device, &mut w_id) };
    if failed(hr) { Err(hr) } else { Ok(w_id) }
}

/// C `IMMDeviceCollection::GetCount` (S-065-R03).
///
/// # Safety
///
/// `collection` is a live `IMMDeviceCollection`.
pub unsafe fn get_count(collection: *mut c_void) -> Result<u32, HRESULT> {
    let mut count: u32 = 0;
    // SAFETY: `collection` is live; the slot is the IDL's first interface
    // method; `count` is valid out-param storage.
    let hr = unsafe {
        (vtable_of::<ImmDeviceCollectionVtable>(collection).get_count)(collection, &mut count)
    };
    if failed(hr) { Err(hr) } else { Ok(count) }
}

/// C `IMMDeviceCollection::Item` (S-065-R04).
///
/// Returns the `IMMDevice` pointer on success (a new reference — the
/// caller owns it).
///
/// # Safety
///
/// `collection` is a live `IMMDeviceCollection`; `idx` < the collection's
/// count; `out` is valid out-param storage.
pub unsafe fn item(collection: *mut c_void, idx: u32) -> Result<*mut c_void, HRESULT> {
    let mut device: *mut c_void = std::ptr::null_mut();
    // SAFETY: `collection` is live; the slot is the IDL's second interface
    // method; `device` is valid out-param storage; on success it holds a
    // new COM reference.
    let hr = unsafe {
        (vtable_of::<ImmDeviceCollectionVtable>(collection).item)(collection, idx, &mut device)
    };
    if failed(hr) { Err(hr) } else { Ok(device) }
}

/// C `IPropertyStore::GetValue` (S-065-R04).
///
/// # Safety
///
/// `store` is a live `IPropertyStore`; `key` points to a live PROPERTYKEY;
/// `pv` is valid PROPVARIANT storage (initialised with [`PropVariantInit`];
/// the variant must be cleared with [`PropVariantClear`] afterwards).
pub unsafe fn get_value(
    store: *mut c_void,
    key: *const PropertyKey,
    pv: *mut PropVariant,
) -> Result<(), HRESULT> {
    // SAFETY: `store` is live; the slot is the IDL's first interface
    // method; `key`/`pv` per the caller's invariant.
    let hr = unsafe { (vtable_of::<PropertyStoreVtable>(store).get_value)(store, key, pv) };
    if failed(hr) { Err(hr) } else { Ok(()) }
}

/// C `IAudioClient::Initialize` (S-065-R08 step 5).
///
/// # Safety
///
/// `client` is a live `IAudioClient`; `format` is a valid WAVEFORMATEX,
/// live for the call; `audio_session_guid` is NULL or a live GUID.
pub unsafe fn initialize(
    client: *mut c_void,
    share_mode: i32,
    stream_flags: u32,
    buffer_duration: i64,
    periodicity: i64,
    format: *const WaveFormatEx,
    audio_session_guid: *const Guid,
) -> Result<(), HRESULT> {
    // SAFETY: `client` is live; the slot is the IDL's first interface
    // method; `format`/`audio_session_guid` per the caller's invariant.
    let hr = unsafe {
        (vtable_of::<AudioClientVtable>(client).initialize)(
            client,
            share_mode,
            stream_flags,
            buffer_duration,
            periodicity,
            format,
            audio_session_guid,
        )
    };
    if failed(hr) { Err(hr) } else { Ok(()) }
}

/// C `IAudioClient::GetBufferSize` (S-065-R08 step 7 — the value is
/// unused; the C keeps the call: it validates the device state).
///
/// # Safety
///
/// `client` is a live `IAudioClient`; `frames` is valid out-param storage.
pub unsafe fn get_buffer_size(client: *mut c_void, frames: *mut u32) -> Result<(), HRESULT> {
    // SAFETY: `client` is live; the slot is the IDL's second interface
    // method; `frames` is valid out-param storage.
    let hr = unsafe { (vtable_of::<AudioClientVtable>(client).get_buffer_size)(client, frames) };
    if failed(hr) { Err(hr) } else { Ok(()) }
}

/// C `IAudioClient::GetCurrentPadding` (S-065-R10 step 4).
///
/// Returns the padding (the frames queued in the client's buffer) on
/// success.
///
/// # Safety
///
/// `client` is a live `IAudioClient`.
pub unsafe fn get_current_padding(client: *mut c_void) -> Result<u32, HRESULT> {
    let mut padding: u32 = 0;
    // SAFETY: `client` is live; the slot is the IDL's fourth interface
    // method; `padding` is valid out-param storage.
    let hr = unsafe {
        (vtable_of::<AudioClientVtable>(client).get_current_padding)(client, &mut padding)
    };
    if failed(hr) { Err(hr) } else { Ok(padding) }
}

/// C `IAudioClient::GetMixFormat` (S-065-R08 step 4).
///
/// Returns the CoTaskMem-allocated mix format on success — the caller frees
/// it with [`CoTaskMemFree`].
///
/// # Safety
///
/// `client` is a live `IAudioClient`.
pub unsafe fn get_mix_format(client: *mut c_void) -> Result<*mut WaveFormatEx, HRESULT> {
    let mut format: *mut WaveFormatEx = std::ptr::null_mut();
    // SAFETY: `client` is live; the slot is the IDL's sixth interface
    // method; `format` is valid out-param storage; on success it holds a
    // CoTaskMem-allocated format (the caller frees it).
    let hr =
        unsafe { (vtable_of::<AudioClientVtable>(client).get_mix_format)(client, &mut format) };
    if failed(hr) { Err(hr) } else { Ok(format) }
}

/// C `IAudioClient::GetService` (S-065-R08 step 8).
///
/// Returns the requested interface pointer on success (a new reference —
/// the caller owns it; the interface is the one `iid` names).
///
/// # Safety
///
/// `client` is a live `IAudioClient`; `iid` points to a live GUID; `out` is
/// valid out-param storage.
pub unsafe fn get_service(client: *mut c_void, iid: *const Guid) -> Result<*mut c_void, HRESULT> {
    let mut iface: *mut c_void = std::ptr::null_mut();
    // SAFETY: `client` is live; the slot is the IDL's twelfth interface
    // method; `iid`/`out` per the caller's invariant; on success `iface`
    // holds a new COM reference.
    let hr =
        unsafe { (vtable_of::<AudioClientVtable>(client).get_service)(client, iid, &mut iface) };
    if failed(hr) { Err(hr) } else { Ok(iface) }
}

/// C `IAudioClient::Start` (S-065-R08 step 9).
///
/// # Safety
///
/// `client` is a live `IAudioClient`.
pub unsafe fn start(client: *mut c_void) -> Result<(), HRESULT> {
    // SAFETY: `client` is live; the slot is the IDL's eighth interface
    // method.
    let hr = unsafe { (vtable_of::<AudioClientVtable>(client).start)(client) };
    if failed(hr) { Err(hr) } else { Ok(()) }
}

/// C `IAudioClient::Stop` (S-065-R11/R12 — the return value is not checked
/// at the C call sites).
///
/// # Safety
///
/// `client` is a live `IAudioClient`.
pub unsafe fn stop(client: *mut c_void) -> Result<(), HRESULT> {
    // SAFETY: `client` is live; the slot is the IDL's ninth interface
    // method.
    let hr = unsafe { (vtable_of::<AudioClientVtable>(client).stop)(client) };
    if failed(hr) { Err(hr) } else { Ok(()) }
}

/// C `IAudioRenderClient::GetBuffer` (S-065-R10 step 6 — Q-7: a failure is
/// a full reconnect).
///
/// Returns the client's buffer pointer on success (valid until
/// `ReleaseBuffer`; the caller must not free it).
///
/// # Safety
///
/// `render` is a live `IAudioRenderClient`; `out` is valid out-param
/// storage.
pub unsafe fn get_buffer(render: *mut c_void, frames: u32) -> Result<*mut u8, HRESULT> {
    let mut data: *mut u8 = std::ptr::null_mut();
    // SAFETY: `render` is live; the slot is the IDL's first interface
    // method; `out` is valid out-param storage; on success it points into
    // the client's buffer (valid until ReleaseBuffer).
    let hr = unsafe {
        (vtable_of::<AudioRenderClientVtable>(render).get_buffer)(render, frames, &mut data)
    };
    if failed(hr) { Err(hr) } else { Ok(data) }
}

/// C `IAudioRenderClient::ReleaseBuffer` (S-065-R10 step 9 — Q-7: a
/// failure is a full reconnect).
///
/// # Safety
///
/// `render` is a live `IAudioRenderClient`; the buffer from the matching
/// `GetBuffer` is live.
pub unsafe fn release_buffer(render: *mut c_void, frames: u32, flags: u32) -> Result<(), HRESULT> {
    // SAFETY: `render` is live; the slot is the IDL's second interface
    // method; `frames`/`flags` per the C call site.
    let hr = unsafe {
        (vtable_of::<AudioRenderClientVtable>(render).release_buffer)(render, frames, flags)
    };
    if failed(hr) { Err(hr) } else { Ok(()) }
}
