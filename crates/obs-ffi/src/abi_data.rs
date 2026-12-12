//! P1-25.6 (WP-43): the C ABI for `obs-data.c` (S-014) — the full
//! `obs_data_t` / `obs_data_item_t` / `obs_data_array_t` surface (the 156
//! EXPORT symbols of `libobs/obs-data.h`). The last WP-43 full-bridge wall
//! item after `obs-properties.c` (P1-27.6) and `config-file.c` (P1-09.5).
//!
//! The C handles are opaque in both builds, so the bridge is the only place
//! that knows what lives behind them. The layout (the P1-27.6 pattern):
//!
//! - every object is one `Box<CData>` holding the crate [`ObsData`] plus
//!   one clone per outstanding C handle reference (`objs`) and the C-owned
//!   (`bstrdup`) string/json slots — the C `obs_data_t *` is the box address;
//! - every array is one `Box<CArr>` (the same shape, no slots);
//! - every item handle is one `Box<CItem>` (the crate [`ObsDataItem`] plus
//!   its slots).
//!
//! Reference counting and handle identity: the crate's `Rc` mirrors the C
//! refcount exactly (S-014 §4.3 — `Rc::strong_count` IS the count the C
//! `refs`/`a_refs` conformance vectors observe; the P1-26.1 mirror test
//! pins that in Rust). Every C handle reference therefore owns exactly one
//! crate clone in the box's `objs`: `obs_data_create`/`get_obj`/`addref`
//! push one, `release` pops one, and the box (with its slots) is freed when
//! the last handle reference goes — the C release-frees-at-zero cascade
//! runs through the crate's `Rc` drop. Two C handles for the same underlying
//! object (a `get_obj` of an already-boxed object) share one box, so the
//! runner's pointer-identity checks (`same`) pass; a registry of the crate
//! `Rc` identity ([`ObsData::as_opaque`] and friends) resolves an existing
//! box before creating a new one.
//!
//! Refcount observation: the conformance runner's `refs`/`a_refs`/`item_refs`
//! commands read the first `long` of the C handle (the C struct's
//! `volatile long ref` field). The bridge boxes carry that mirror at offset
//! 0 (`#[repr(C)]`, the `refcount` field) and refresh EVERY registered
//! box's mirror from `Rc::strong_count` after every call that can change a
//! count ([`sync_mirrors`]) — internal reference changes (a container
//! taking or releasing a child's reference) are invisible to the box that
//! holds the child, so the walk is the only uniformly correct refresh.
//!
//! shortcut: the mirror walk is O(live boxes) per call (three registry
//! locks + one `Rc::strong_count` read per box) — conformance-grade; the
//! upgrade path is a reverse index of the addresses an operation touched,
//! if the swap build ever ships beyond the conformance/ABI harness.
//!
//! Pointer stability: the crate returns owned copies that die with the call,
//! so each string/json getter keeps a C-owned slot (the P1-09.5
//! `value_slot` pattern): a getter returns the stored pointer while the
//! value text is unchanged and refreshes it (freeing the old copy) when the
//! value changes. C's law is "valid until the value changes, is removed, or
//! the object dies"; the bridge's slots are never dangling (a removed value
//! refreshes the slot to the zero value instead of freeing it), so a bridge
//! pointer is valid at least as long as the C one. The item name is
//! immutable after creation, so its slot is set once. `get_last_json`
//! mirrors the C single-buffer behaviour (the most recent `get_json*`
//! content; NULL before the first call). Names, string values and fps
//! options cross the boundary byte-exactly (the crate's `_bytes` API —
//! S-014 §4.1/§9: names are byte strings, invalid UTF-8 included; bug
//! review round 1 made every name-taking export byte-exact — the setters
//! were so all along, the lookups were not); the safe loader's JSON file
//! path is the one remaining lossy crossing (the `Path` conversion — the
//! plain loader passes the path through byte-exactly to the C platform
//! file API); the JSON output of the data the vectors build is
//! byte-identical.
//!
//! JSON byte-identity (the P1-24.3 contract): every json path routes to the
//! crate's port (the P1-24.1/.2 renderer, byte-identical to jansson 2.15.1
//! per the corpus round trip + the `obsdata/` vectors); the bridge adds no
//! formatting of its own. `obs_data_create_from_json_file` reads through
//! the C platform file API (`os_quick_read_utf8_file` — the conformance
//! runners' providers trace/serve it, as the C reference does);
//! `obs_data_save_json` writes through the C platform file API the same
//! way (`os_quick_write_utf8_file`, no BOM — the C `save_json` marker is
//! false); the `*_safe` variants keep the crate's temp/backup writers (no
//! vector traces them in the swap build).
//!
//! NULL handling: the C reference dereferences a NULL `obs_data_t` in most
//! functions (the D2 defect — a NULL item name crashes even on an empty
//! object; the vectors demand a conforming no-crash: reads return the
//! type's zero, writes/erases are no-ops). The bridge is defensive there:
//! NULL handle → the missing-value result / no-op / NULL / false; a NULL
//! name in a getter reads the missing value, in a setter/erase it is a
//! no-op. The vectorized NULL cases (`01-scalars`, `18-null-name-crash`)
//! pin this. `set_string` with a NULL value stores the empty string (the
//! C behaviour the `01-scalars` vector pins).
//!
//! The crate has no logger (the properties/config precedent), so the bridge
//! emits the logs it documents: `create_from_json`'s parse failure logs
//! `"obs-data.c: [obs_data_create_from_json] Failed reading json string
//! (%d): %s"` at LOG_ERROR with jansson's error line + text
//! ([od::json::ParseError] — the crate's parser carries them, the
//! `16-json-read-errors` vector pins the texts), and the
//! `create_from_json_file_safe` backup LOG_WARNING ("attempting backup
//! file") from the crate's reported trigger.
//!
//! Callbacks: `obs_data_array_enum`'s `cb` is the one function-pointer
//! parameter on this surface (verified against all 156 declarations) — the
//! P1-27.6 F-2 `Option<fn>` rule applies ([`DataEnumFn`]). The callback
//! sees each element's handle WITHOUT a net reference change (the C passes
//! a borrowed raw pointer): an already-boxed element's box address is
//! passed as-is; an unboxed element gets a transient box that is released
//! after the callback (a `refs` read INSIDE the callback of an unboxed
//! element is the one case that differs from C — the transient box's clone
//! is live during the call; unvectorized).
//!
//! Re-entrancy caveat: the crate's `RefCell` model borrows the array for
//! the whole `obs_data_array_enum` walk — a callback that calls back into
//! the SAME array (e.g. `obs_data_array_count` on it) panics where C would
//! not (the vectors' callbacks only read the element objects). The
//! D4-class handle-safety issues of the C reference (item handles dangled
//! by growth) are structurally gone (the crate's `Rc` item handles, the
//! D4 fix).

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_long, c_void};
use std::sync::Mutex;

use obs_data as od;
use obs_math::{Quat, Vec2, Vec3, Vec4};
use od::api::{
    FpsOption, data_clear, data_erase_bytes, data_item_set_autoselect_frames_per_second,
    data_item_set_default_frames_per_second, data_item_set_frames_per_second,
    data_set_autoselect_frames_per_second_bytes, data_set_default_frames_per_second_bytes,
    data_set_frames_per_second_bytes,
};
use od::io::{
    SafeWriteOutcome, data_create_from_json_bytes, data_create_from_json_file_safe_ex,
    data_get_json, data_get_json_defaults, data_get_json_pretty, data_get_json_pretty_defaults,
    data_get_last_json, os_quick_write_utf8_file_safe_ex,
};
use od::model::{
    NumType, ObsData, ObsDataArray, ObsDataItem, Ty, array_count, array_enum, array_erase,
    array_insert, array_item, array_push_back, array_push_back_array, data_apply, data_first,
    data_get_defaults, data_item_byname_bytes, data_item_gettype, data_item_next,
    data_item_numtype, data_item_release, data_item_remove,
};

use crate::abi_common::{bfree, bstrdup_bytes, c_bytes};
use crate::abi_properties::MediaFramesPerSecond;
use crate::{LOG_ERROR, LOG_WARNING, blog};

// The platform file API (util/platform.h): the JSON file reads go through
// the C API — not the crate's Rust `fs::read` — so the swap build behaves
// like the C reference (the conformance runners link their own providers —
// the helpers runner's tracing fake, the obsdata stubs' real reader,
// modservice's platform-nix.c; production links libobs). Since P1-07.4 the
// staticlib ALSO provides these symbols (abi_platform_c, platform.c in the
// swap set) — the calls go through the `obs_cplatform::obs_ffi_platc_*`
// forwarders (rustc binds an extern reference to a same-crate no_mangle
// definition at codegen time, which would bypass the runner providers at
// the final link).

/// C `void (*)(obs_data_t *data, void *param)` — the `obs_data_array_enum`
/// callback. `Option` (the house F-2 pattern, P1-27.6): a C NULL function
/// pointer is a valid value only as `None`.
pub type DataEnumFn = Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>;

// ---------------------------------------------------------------------------
// the registries (the P1-27.6 pattern: one map per kind keyed by the box
// address — the C handle — plus the Rc-identity → box maps for the handle
// dedup)
// ---------------------------------------------------------------------------

/// A C box pointer stored in the global registries.
///
/// # Safety
/// Raw pointers are not auto-`Send` in this toolchain; the pointers here
/// are only ever dereferenced by the thread that created them (the C flow
/// is single-threaded — the registries exist to resolve a pointer during a
/// live call, never to share it across threads). The test module serializes
/// on [`TEST_LOCK`] so the [`sync_mirrors`] walk (which reads every
/// registered box) never races another test's `Rc` activity.
#[derive(Clone, Copy)]
struct BoxPtr(*mut c_void);
// SAFETY: as above (the registry pattern of abi_properties/abi_config).
unsafe impl Send for BoxPtr {}

type BoxMap = Mutex<Option<HashMap<usize, BoxPtr>>>;
type RcMap = Mutex<Option<HashMap<usize, usize>>>;

static DATA_MAP: BoxMap = Mutex::new(None);
static DATA_RC: RcMap = Mutex::new(None);
static ARR_MAP: BoxMap = Mutex::new(None);
static ARR_RC: RcMap = Mutex::new(None);
static ITEM_MAP: BoxMap = Mutex::new(None);
static ITEM_RC: RcMap = Mutex::new(None);

fn with_data<R>(f: impl FnOnce(&mut HashMap<usize, BoxPtr>) -> R) -> R {
    let mut m = DATA_MAP.lock().unwrap();
    f(m.get_or_insert_with(HashMap::new))
}
fn with_data_rc<R>(f: impl FnOnce(&mut HashMap<usize, usize>) -> R) -> R {
    let mut m = DATA_RC.lock().unwrap();
    f(m.get_or_insert_with(HashMap::new))
}
fn with_arr<R>(f: impl FnOnce(&mut HashMap<usize, BoxPtr>) -> R) -> R {
    let mut m = ARR_MAP.lock().unwrap();
    f(m.get_or_insert_with(HashMap::new))
}
fn with_arr_rc<R>(f: impl FnOnce(&mut HashMap<usize, usize>) -> R) -> R {
    let mut m = ARR_RC.lock().unwrap();
    f(m.get_or_insert_with(HashMap::new))
}
fn with_item<R>(f: impl FnOnce(&mut HashMap<usize, BoxPtr>) -> R) -> R {
    let mut m = ITEM_MAP.lock().unwrap();
    f(m.get_or_insert_with(HashMap::new))
}
fn with_item_rc<R>(f: impl FnOnce(&mut HashMap<usize, usize>) -> R) -> R {
    let mut m = ITEM_RC.lock().unwrap();
    f(m.get_or_insert_with(HashMap::new))
}

// ---------------------------------------------------------------------------
// the box types
// ---------------------------------------------------------------------------

/// The layer index of the three value layers (the slot-map keys).
const L_USER: u8 = 0;
const L_DEFAULT: u8 = 1;
const L_AUTOSELECT: u8 = 2;

/// Refresh one C-owned slot: the stored pointer while the text is
/// unchanged, a refreshed copy (old freed) after a change.
fn slot_update(slot: &mut *mut c_char, cur: &[u8]) -> *const c_char {
    if !(*slot).is_null() {
        // SAFETY: a live `bstrdup` slot (checked non-NULL above).
        let old = unsafe { CStr::from_ptr(*slot as *const c_char) }.to_bytes();
        if old == cur {
            return *slot as *const c_char;
        }
        // SAFETY: the replaced slot, freed exactly once.
        unsafe { bfree(*slot) };
    }
    // SAFETY: C-ABI — `bstrdup_bytes` is a fresh C-owned copy (S-001
    // allocator); the result is stored in the slot immediately.
    let p = unsafe { bstrdup_bytes(cur) };
    *slot = p;
    p as *const c_char
}

/// The C `obs_data_t` allocation: the bridge's strong references to the
/// object (one crate clone per outstanding C handle reference) plus the
/// C-owned string/json slots.
#[repr(C)]
struct CData {
    /// The refcount mirror at offset 0 — the field the conformance
    /// runner's `refs_of` reads (the C struct's `volatile long ref`);
    /// refreshed by [`sync_mirrors`].
    refcount: Cell<c_long>,
    /// The crate `Rc` identity (the registry key; the properties bridge's
    /// handle identity).
    rc: usize,
    /// One crate clone per outstanding C handle reference; the box dies
    /// with the last one (the C release-frees-at-zero cascade).
    objs: Vec<ObsData>,
    /// The four `get_json*` kinds (compact, compact+defaults, pretty,
    /// pretty+defaults), one slot each.
    json: [*mut c_char; 4],
    /// The `get_last_json` slot (the most recent `get_json*` content;
    /// NULL before the first call).
    last_json: *mut c_char,
    /// `(layer, name) -> C-owned value copy` (the string-slot stability
    /// storage; a user and a default value with the same name are
    /// different slots).
    strings: HashMap<(u8, Vec<u8>), *mut c_char>,
    /// Scratch for the fps-getter `option` out-pointer (a C-owned copy
    /// valid until the next fps-get on this box or the box dies — the C
    /// pointer is data-owned; see the module docs).
    option_scratch: *mut c_char,
}

impl Drop for CData {
    fn drop(&mut self) {
        // SAFETY: every slot is NULL or a live C allocation (`bstrdup`),
        // freed exactly once here.
        unsafe {
            for s in self.json.iter_mut() {
                bfree(std::mem::replace(s, std::ptr::null_mut()));
            }
            bfree(std::mem::replace(&mut self.last_json, std::ptr::null_mut()));
            bfree(std::mem::replace(
                &mut self.option_scratch,
                std::ptr::null_mut(),
            ));
            for (_, p) in self.strings.drain() {
                bfree(p);
            }
        }
    }
}

/// The C `obs_data_array_t` allocation (no string slots on this surface).
#[repr(C)]
struct CArr {
    /// The refcount mirror at offset 0 (the `a_refs` command's read).
    refcount: Cell<c_long>,
    rc: usize,
    /// One crate clone per outstanding C handle reference.
    objs: Vec<ObsDataArray>,
}

/// The C `obs_data_item_t` allocation: the handle references plus the
/// item's slots (name + one string slot per getter family: the effective
/// value, the default layer, the autoselect layer).
#[repr(C)]
struct CItem {
    /// The refcount mirror at offset 0 (the `item_refs` command's read).
    refcount: Cell<c_long>,
    rc: usize,
    /// One crate clone per outstanding C handle reference.
    objs: Vec<ObsDataItem>,
    /// The item name slot (immutable after creation — set once).
    name: *mut c_char,
    /// The string slots: 0 = the effective value, 1 = the default layer,
    /// 2 = the autoselect layer.
    strings: [*mut c_char; 3],
    /// The fps-getter `option` scratch (as [`CData::option_scratch`]).
    option_scratch: *mut c_char,
}

impl Drop for CItem {
    fn drop(&mut self) {
        // SAFETY: every slot is NULL or a live C allocation, freed exactly once here.
        unsafe {
            bfree(std::mem::replace(&mut self.name, std::ptr::null_mut()));
            for s in self.strings.iter_mut() {
                bfree(std::mem::replace(s, std::ptr::null_mut()));
            }
            bfree(std::mem::replace(
                &mut self.option_scratch,
                std::ptr::null_mut(),
            ));
        }
    }
}

/// Refresh every registered box's offset-0 mirror from `Rc::strong_count`
/// (the conformance runner reads those fields directly — see the module
/// docs for why the walk is uniform).
fn sync_mirrors() {
    with_data(|m| {
        for bp in m.values() {
            // SAFETY: a live box (the registry entry outlives the call).
            let b = unsafe { &*bp.0.cast::<CData>() };
            if let Some(o) = b.objs.first() {
                b.refcount.set(o.refcount() as c_long);
            }
        }
    });
    with_arr(|m| {
        for bp in m.values() {
            // SAFETY: a live box.
            let b = unsafe { &*bp.0.cast::<CArr>() };
            if let Some(a) = b.objs.first() {
                b.refcount.set(a.refcount() as c_long);
            }
        }
    });
    with_item(|m| {
        for bp in m.values() {
            // SAFETY: a live box.
            let b = unsafe { &*bp.0.cast::<CItem>() };
            if let Some(it) = b.objs.first() {
                b.refcount.set(it.refcount() as c_long);
            }
        }
    });
}

// ---------------------------------------------------------------------------
// handle helpers
// ---------------------------------------------------------------------------

macro_rules! accessors {
    ($of:ident, $of_mut:ident, $with:ident, $ty:ty) => {
        // # Safety
        // `ptr` must be a non-dangling handle stored in this module's registry
        // (the entry outlives every C call that can reach it).
        fn $of(ptr: *mut c_void) -> Option<&'static $ty> {
            let p = $with(|m| m.get(&(ptr as usize)).copied().map(|p| p.0))?;
            // SAFETY: `p` is a box address stored in this module's registry.
            Some(unsafe { &*(p as *const $ty) })
        }

        // # Safety
        // As above, mutable.
        fn $of_mut(ptr: *mut c_void) -> Option<&'static mut $ty> {
            let p = $with(|m| m.get_mut(&(ptr as usize)).copied().map(|p| p.0))?;
            // SAFETY: `p` is a box address stored in this module's registry.
            Some(unsafe { &mut *(p as *mut $ty) })
        }
    };
}
accessors!(data_of, data_of_mut, with_data, CData);
accessors!(arr_of, arr_of_mut, with_arr, CArr);
accessors!(item_of, item_of_mut, with_item, CItem);

/// Own `o` as one C handle reference: the existing box of the same object
/// (the `Rc` identity dedup — the `same` pointer identity) with one more
/// clone, or a fresh box.
fn data_bind(o: ObsData) -> *mut c_void {
    let rc = o.as_opaque() as usize;
    if let Some(addr) = with_data_rc(|m| m.get(&rc).copied()) {
        let addr = addr as *mut c_void;
        if let Some(b) = data_of_mut(addr) {
            b.objs.push(o);
            return addr;
        }
    }
    let ptr = Box::into_raw(Box::new(CData {
        refcount: Cell::new(o.refcount() as c_long),
        rc,
        objs: vec![o],
        json: [std::ptr::null_mut(); 4],
        last_json: std::ptr::null_mut(),
        strings: HashMap::new(),
        option_scratch: std::ptr::null_mut(),
    })) as *mut c_void;
    with_data(|m| {
        m.insert(ptr as usize, BoxPtr(ptr));
    });
    with_data_rc(|m| {
        m.insert(rc, ptr as usize);
    });
    ptr
}

/// Release one handle reference; free the box (and its slots) at zero.
fn data_unbind(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    if let Some(b) = data_of_mut(ptr) {
        b.objs.pop();
    }
    // The box dies when no handle reference is left.
    let rc = match data_of(ptr) {
        Some(b) if b.objs.is_empty() => b.rc,
        _ => return,
    };
    with_data(|m| {
        m.remove(&(ptr as usize));
    });
    with_data_rc(|m| {
        m.remove(&rc);
    });
    // SAFETY: the registry entry (checked above) owns the box; the drop
    // frees the slots and releases the crate references.
    unsafe { drop(Box::from_raw(ptr as *mut CData)) };
}

fn data_addref(ptr: *mut c_void) {
    if let Some(b) = data_of_mut(ptr)
        && let Some(o) = b.objs.first().cloned()
    {
        b.objs.push(o);
    }
}

fn arr_bind(a: ObsDataArray) -> *mut c_void {
    let rc = a.as_opaque() as usize;
    if let Some(addr) = with_arr_rc(|m| m.get(&rc).copied()) {
        let addr = addr as *mut c_void;
        if let Some(b) = arr_of_mut(addr) {
            b.objs.push(a);
            return addr;
        }
    }
    let ptr = Box::into_raw(Box::new(CArr {
        refcount: Cell::new(a.refcount() as c_long),
        rc,
        objs: vec![a],
    })) as *mut c_void;
    with_arr(|m| {
        m.insert(ptr as usize, BoxPtr(ptr));
    });
    with_arr_rc(|m| {
        m.insert(rc, ptr as usize);
    });
    ptr
}

fn arr_unbind(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    if let Some(b) = arr_of_mut(ptr) {
        b.objs.pop();
    }
    let rc = match arr_of(ptr) {
        Some(b) if b.objs.is_empty() => b.rc,
        _ => return,
    };
    with_arr(|m| {
        m.remove(&(ptr as usize));
    });
    with_arr_rc(|m| {
        m.remove(&rc);
    });
    // SAFETY: the registry entry (checked above) owns the box.
    unsafe { drop(Box::from_raw(ptr as *mut CArr)) };
}

fn arr_addref(ptr: *mut c_void) {
    if let Some(b) = arr_of_mut(ptr)
        && let Some(a) = b.objs.first().cloned()
    {
        b.objs.push(a);
    }
}

fn item_bind(it: ObsDataItem) -> *mut c_void {
    let rc = it.as_opaque() as usize;
    if let Some(addr) = with_item_rc(|m| m.get(&rc).copied()) {
        let addr = addr as *mut c_void;
        if let Some(b) = item_of_mut(addr) {
            b.objs.push(it);
            return addr;
        }
    }
    let ptr = Box::into_raw(Box::new(CItem {
        refcount: Cell::new(it.refcount() as c_long),
        rc,
        objs: vec![it],
        name: std::ptr::null_mut(),
        strings: [std::ptr::null_mut(); 3],
        option_scratch: std::ptr::null_mut(),
    })) as *mut c_void;
    with_item(|m| {
        m.insert(ptr as usize, BoxPtr(ptr));
    });
    with_item_rc(|m| {
        m.insert(rc, ptr as usize);
    });
    ptr
}

/// Pop one handle reference from the item box (the caller keeps the
/// handle); the box is freed by [`item_finalize`] when none is left.
fn item_pop(ptr: *mut c_void) -> Option<ObsDataItem> {
    let b = item_of_mut(ptr)?;
    b.objs.pop()
}

/// Free the item box when no handle reference is left.
fn item_finalize(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    let rc = match item_of(ptr) {
        Some(b) if b.objs.is_empty() => b.rc,
        _ => return,
    };
    with_item(|m| {
        m.remove(&(ptr as usize));
    });
    with_item_rc(|m| {
        m.remove(&rc);
    });
    // SAFETY: the registry entry (checked above) owns the box.
    unsafe { drop(Box::from_raw(ptr as *mut CItem)) };
}

// ---------------------------------------------------------------------------
// conversion helpers
// ---------------------------------------------------------------------------

/// A NULL-safe C string as a lossy owned `String` — only the JSON file
/// path/extension crossing uses it (Rust's `Path` needs a lossy
/// conversion; the vectors use ASCII paths). Names, string values and fps
/// options go through [`c_bytes`] byte-exactly (the crate's `_bytes` API).
fn cname(p: *const c_char) -> Option<String> {
    c_bytes(p).map(|b| String::from_utf8_lossy(b).into_owned())
}

/// The `(layer, name)` string slot of a data box (the refresh-if-changed
/// law; the config bridge's `value_slot` pattern).
fn str_slot(b: &mut CData, layer: u8, name: &[u8], cur: &[u8]) -> *const c_char {
    let key = (layer, name.to_vec());
    if let Some(slot) = b.strings.get_mut(&key) {
        return slot_update(slot, cur);
    }
    // SAFETY: C-ABI — a fresh C-owned copy, stored in the map immediately.
    let p = unsafe { bstrdup_bytes(cur) };
    b.strings.insert(key, p);
    p as *const c_char
}

/// The C `enum obs_data_type` codes (OBS_DATA_NULL = 0 … OBS_DATA_ARRAY
/// = 5; a crate item always has a type, NULL is the NULL-handle case).
fn ty_code(t: Ty) -> u32 {
    match t {
        Ty::String => 1,
        Ty::Number => 2,
        Ty::Bool => 3,
        Ty::Obj => 4,
        Ty::Arr => 5,
    }
}

/// The C `enum obs_data_number_type` codes.
fn numtype_code(t: NumType) -> u32 {
    match t {
        NumType::Invalid => 0,
        NumType::Int => 1,
        NumType::Double => 2,
    }
}

/// The fps-get core for one data box: call the crate, write the fps out
/// and the option scratch (the C `option` out-pointer is data-owned; the
/// bridge keeps the copy in the box's scratch slot — valid until the next
/// fps-get on this box or the box dies).
/// The crate fps getter by name (the [`fps_get_c`] routing target).
type FpsGetByName = fn(&ObsData, &[u8], Option<&mut (u32, u32)>, &mut FpsOption) -> bool;

fn fps_get_c(
    b: &mut CData,
    get: FpsGetByName,
    name: &[u8],
    fps: *mut MediaFramesPerSecond,
    option: *mut *const c_char,
) -> bool {
    let mut opt = if option.is_null() {
        FpsOption::NotRequested
    } else {
        FpsOption::Unset
    };
    let want_fps = !fps.is_null();
    // C: the fps out is written ONLY when both members exist (the caller's
    // preset survives the missing-member cases); seeding the pair from the
    // C struct and writing it back unconditionally reproduces that.
    let mut pair = if want_fps {
        // SAFETY: `fps` is a live C struct (checked above).
        unsafe { ((*fps).numerator, (*fps).denominator) }
    } else {
        (0u32, 0u32)
    };
    let r = get(
        &b.objs[0],
        name,
        if want_fps { Some(&mut pair) } else { None },
        &mut opt,
    );
    if want_fps {
        // SAFETY: `fps` is a live C struct (checked above).
        unsafe {
            (*fps).numerator = pair.0;
            (*fps).denominator = pair.1;
        }
    }
    if let FpsOption::Value(s) = opt
        && !option.is_null()
    {
        // SAFETY: C-ABI — a fresh C-owned copy.
        let p = unsafe { bstrdup_bytes(&s) };
        let old = std::mem::replace(&mut b.option_scratch, p);
        if !old.is_null() {
            // SAFETY: the replaced scratch slot, freed exactly once.
            unsafe { bfree(old) };
        }
        // SAFETY: `option` is a live out pointer (checked above).
        unsafe { *option = p as *const c_char };
    }
    r
}

/// The fps-get core for one item box (as [`fps_get_c`]).
fn fps_get_item_c(
    b: &mut CItem,
    get: fn(&ObsDataItem, Option<&mut (u32, u32)>, &mut FpsOption) -> bool,
    fps: *mut MediaFramesPerSecond,
    option: *mut *const c_char,
) -> bool {
    let mut opt = if option.is_null() {
        FpsOption::NotRequested
    } else {
        FpsOption::Unset
    };
    let want_fps = !fps.is_null();
    // As [`fps_get_c`]: the caller's preset survives the missing cases.
    let mut pair = if want_fps {
        // SAFETY: `fps` is a live C struct (checked above).
        unsafe { ((*fps).numerator, (*fps).denominator) }
    } else {
        (0u32, 0u32)
    };
    let r = get(
        &b.objs[0],
        if want_fps { Some(&mut pair) } else { None },
        &mut opt,
    );
    if want_fps {
        // SAFETY: `fps` is a live C struct (checked above).
        unsafe {
            (*fps).numerator = pair.0;
            (*fps).denominator = pair.1;
        }
    }
    if let FpsOption::Value(s) = opt
        && !option.is_null()
    {
        // SAFETY: C-ABI — a fresh C-owned copy.
        let p = unsafe { bstrdup_bytes(&s) };
        let old = std::mem::replace(&mut b.option_scratch, p);
        if !old.is_null() {
            // SAFETY: the replaced scratch slot, freed exactly once.
            unsafe { bfree(old) };
        }
        // SAFETY: `option` is a live out pointer (checked above).
        unsafe { *option = p as *const c_char };
    }
    r
}

// ---------------------------------------------------------------------------
// main usage functions
// ---------------------------------------------------------------------------

/// C `obs_data_create()` (S-014 R01): a fresh object, refcount 1.
///
/// # Safety
/// No arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_create() -> *mut c_void {
    let ptr = data_bind(ObsData::create());
    sync_mirrors();
    ptr
}

/// C `obs_data_create_from_json(json_string)` (S-014 R70): the parse
/// failure logs the C message with jansson's line + text and returns NULL.
///
/// # Safety
/// `json_string` is NULL or a live NUL-terminated string (borrowed only for
/// the copy).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_create_from_json(json_string: *const c_char) -> *mut c_void {
    let parsed = match c_bytes(json_string) {
        // C: json_loads(NULL) fails with line -1 and "wrong arguments"
        None => {
            log_json_parse_error(-1, "wrong arguments");
            None
        }
        Some(bytes) => Some(data_create_from_json_bytes(bytes)),
    };
    let ptr = match parsed {
        Some(Ok(o)) => data_bind(o),
        Some(Err(e)) => {
            log_json_parse_error(e.line as c_int, &e.text);
            std::ptr::null_mut()
        }
        None => std::ptr::null_mut(),
    };
    sync_mirrors();
    ptr
}

/// The C's `blog(LOG_ERROR, "obs-data.c: [obs_data_create_from_json] Failed
/// reading json string (%d): %s", error.line, error.text)` — jansson's
/// `json_error_t` line + text.
fn log_json_parse_error(line: c_int, text: &str) {
    blog(
        LOG_ERROR,
        &format!(
            "obs-data.c: [obs_data_create_from_json] Failed reading json string ({line}): {text}"
        ),
    );
}

/// C `obs_data_create_from_json_file(json_file)` (S-014 R70).
///
/// # Safety
/// `json_file` is NULL or a live NUL-terminated path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_create_from_json_file(json_file: *const c_char) -> *mut c_void {
    if json_file.is_null() {
        return std::ptr::null_mut();
    }
    // C: read raw through the platform file API (BOM stripped, no
    // validation) -> create_from_json (the parse failure logs); a read
    // failure is silent.
    // SAFETY: json_file is a live NUL-terminated path (checked above).
    let raw = unsafe { obs_cplatform::obs_ffi_platc_quick_read_utf8_file(json_file) };
    let ptr = if raw.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: raw is a live NUL-terminated buffer (the platform API's contract).
        let bytes = unsafe { CStr::from_ptr(raw) }.to_bytes();
        let out = match data_create_from_json_bytes(bytes) {
            Ok(o) => data_bind(o),
            Err(e) => {
                log_json_parse_error(e.line as c_int, &e.text);
                std::ptr::null_mut()
            }
        };
        // SAFETY: raw came from the platform file API's bmalloc allocator.
        unsafe { bfree(raw) };
        out
    };
    sync_mirrors();
    ptr
}

/// C `obs_data_create_from_json_file_safe(json_file, backup_ext)` (S-014
/// R71; the crate consumes the backup internally — the C's backup
/// LOG_WARNING is not emittable, module docs).
///
/// # Safety
/// `json_file` is NULL or a live NUL-terminated path; `backup_ext` is NULL
/// or a live NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_create_from_json_file_safe(
    json_file: *const c_char,
    backup_ext: *const c_char,
) -> *mut c_void {
    let Some(path) = cname(json_file) else {
        return std::ptr::null_mut();
    };
    let ext = cname(backup_ext).unwrap_or_default();
    let outcome = data_create_from_json_file_safe_ex(&path, &ext);
    // the C's log sequence: the primary parse error, the backup warning,
    // the retried load's parse error (the crate reports the triggers; it
    // has no logger).
    if let Some(e) = &outcome.primary_error {
        log_json_parse_error(e.line as c_int, &e.text);
    }
    if outcome.backup_attempted {
        blog(
            LOG_WARNING,
            "obs-data.c: [obs_data_create_from_json_file_safe] attempting backup file",
        );
    }
    if let Some(e) = &outcome.retry_error {
        log_json_parse_error(e.line as c_int, &e.text);
    }
    let ptr = match outcome.data {
        Some(o) => data_bind(o),
        None => std::ptr::null_mut(),
    };
    sync_mirrors();
    ptr
}

/// C `obs_data_addref(data)` (S-014 R01): +1 handle reference.
///
/// # Safety
/// `data` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_addref(data: *mut c_void) {
    data_addref(data);
    sync_mirrors();
}

/// C `obs_data_release(data)` (S-014 R01): -1 handle reference; the object
/// (with its slots and its value references) dies at zero — the C
/// release-frees-at-zero cascade through the crate's `Rc` drop.
///
/// # Safety
/// `data` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_release(data: *mut c_void) {
    data_unbind(data);
    sync_mirrors();
}

/// C `obs_data_get_json(data)` (S-014 R80): the compact JSON; the C-owned
/// slot, stable while the content is unchanged (module docs).
///
/// # Safety
/// `data` is NULL or a live handle of this module. NULL → NULL (the C
/// `get_json(NULL)`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_json(data: *mut c_void) -> *const c_char {
    let Some(b) = data_of_mut(data) else {
        return std::ptr::null();
    };
    let text = data_get_json(&b.objs[0]);
    slot_update(&mut b.json[0], text.as_bytes())
}

/// C `obs_data_get_json_with_defaults(data)` (S-014 R80).
///
/// # Safety
/// `data` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_json_with_defaults(data: *mut c_void) -> *const c_char {
    let Some(b) = data_of_mut(data) else {
        return std::ptr::null();
    };
    let text = data_get_json_defaults(&b.objs[0]);
    slot_update(&mut b.json[1], text.as_bytes())
}

/// C `obs_data_get_json_pretty(data)` (S-014 R80).
///
/// # Safety
/// `data` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_json_pretty(data: *mut c_void) -> *const c_char {
    let Some(b) = data_of_mut(data) else {
        return std::ptr::null();
    };
    let text = data_get_json_pretty(&b.objs[0]);
    slot_update(&mut b.json[2], text.as_bytes())
}

/// C `obs_data_get_json_pretty_with_defaults(data)` (S-014 R80).
///
/// # Safety
/// `data` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_json_pretty_with_defaults(
    data: *mut c_void,
) -> *const c_char {
    let Some(b) = data_of_mut(data) else {
        return std::ptr::null();
    };
    let text = data_get_json_pretty_defaults(&b.objs[0]);
    slot_update(&mut b.json[3], text.as_bytes())
}

/// C `obs_data_get_last_json(data)` (S-014 R81, QUIRK Q4): the most recent
/// `get_json*` content; NULL before the first call.
///
/// # Safety
/// `data` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_last_json(data: *mut c_void) -> *const c_char {
    let Some(b) = data_of_mut(data) else {
        return std::ptr::null();
    };
    match data_get_last_json(&b.objs[0]) {
        Some(text) => slot_update(&mut b.last_json, text.as_bytes()),
        None => std::ptr::null(),
    }
}

/// C `obs_data_save_json(data, file)` (S-014 R72): the compact JSON to the
/// file (no BOM). NULL handle/file → false (the C writes nothing).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `file` is NULL or a live
/// NUL-terminated path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_save_json(data: *mut c_void, file: *const c_char) -> bool {
    let Some(b) = data_of_mut(data) else {
        return false;
    };
    if file.is_null() {
        return false;
    }
    // C: save_json writes obs_data_get_json(data) — the data->json buffer
    // (the last_json source); keep the bridge's slots in step.
    let text = data_get_json(&b.objs[0]);
    slot_update(&mut b.json[0], text.as_bytes());
    slot_update(&mut b.last_json, text.as_bytes());
    // C: write through the platform file API (the conformance runners'
    // providers trace/serve it).
    // SAFETY: file is a live NUL-terminated path (checked above) and text
    // outlives the call.
    unsafe {
        obs_cplatform::obs_ffi_platc_quick_write_utf8_file(
            file,
            text.as_ptr().cast(),
            text.len(),
            false,
        )
    }
}

/// C `obs_data_save_json_safe(data, file, temp_ext, backup_ext)` (S-014
/// R72; the crate's temp/backup rename, S-023-R60).
///
/// # Safety
/// `data` is NULL or a live handle of this module; the strings are NULL or
/// live NUL-terminated paths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_save_json_safe(
    data: *mut c_void,
    file: *const c_char,
    temp_ext: *const c_char,
    backup_ext: *const c_char,
) -> bool {
    let (Some(b), Some(path)) = (data_of_mut(data), cname(file)) else {
        return false;
    };
    let text = data_get_json(&b.objs[0]);
    slot_update(&mut b.json[0], text.as_bytes());
    slot_update(&mut b.last_json, text.as_bytes());
    safe_write(&path, text.as_bytes(), temp_ext, backup_ext)
}

/// C `obs_data_save_json_pretty_safe(data, file, temp_ext, backup_ext)`
/// (S-014 R72).
///
/// # Safety
/// `data` is NULL or a live handle of this module; the strings are NULL or
/// live NUL-terminated paths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_save_json_pretty_safe(
    data: *mut c_void,
    file: *const c_char,
    temp_ext: *const c_char,
    backup_ext: *const c_char,
) -> bool {
    let (Some(b), Some(path)) = (data_of_mut(data), cname(file)) else {
        return false;
    };
    let text = data_get_json_pretty(&b.objs[0]);
    slot_update(&mut b.json[2], text.as_bytes());
    slot_update(&mut b.last_json, text.as_bytes());
    safe_write(&path, text.as_bytes(), temp_ext, backup_ext)
}

/// The C `os_quick_write_utf8_file_safe` core with its two LOG_ERROR
/// lines (the crate reports the stage; the bridge logs — the config
/// bridge's precedent; the comparison ignores the log text, the levels
//  and positions matter).
fn safe_write(path: &str, text: &[u8], temp_ext: *const c_char, backup_ext: *const c_char) -> bool {
    let outcome = os_quick_write_utf8_file_safe_ex(
        path,
        text,
        false,
        cname(temp_ext).as_deref(),
        cname(backup_ext).as_deref(),
    );
    match outcome {
        SafeWriteOutcome::Ok => true,
        SafeWriteOutcome::InvalidTempExt => {
            blog(
                LOG_ERROR,
                "os_quick_write_utf8_file_safe: invalid temporary extension specified",
            );
            false
        }
        SafeWriteOutcome::TempWriteFailed(temp) => {
            blog(
                LOG_ERROR,
                &format!("os_quick_write_utf8_file_safe: failed to write to {temp}"),
            );
            false
        }
        SafeWriteOutcome::ReplaceFailed => false, // C: no log
    }
}

/// C `obs_data_apply(target, apply_data)` (S-014 R32): the user layers of
/// `apply_data` into `target` (deepcopy; NULL members skipped).
///
/// # Safety
/// Both handles are NULL or live handles of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_apply(target: *mut c_void, apply_data: *mut c_void) {
    if let (Some(t), Some(s)) = (data_of(target), data_of(apply_data)) {
        data_apply(&t.objs[0], &s.objs[0]);
    }
    sync_mirrors();
}

/// C `obs_data_erase(data, name)` (S-014 R31).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_erase(data: *mut c_void, name: *const c_char) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    data_erase_bytes(&b.objs[0], nm);
    sync_mirrors();
}

/// C `obs_data_clear(data)` (S-014 R31): remove the user layer of every
/// item (the items stay).
///
/// # Safety
/// `data` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_clear(data: *mut c_void) {
    let Some(b) = data_of_mut(data) else {
        return;
    };
    data_clear(&b.objs[0]);
    sync_mirrors();
}

/// C `obs_data_get_defaults(data)` (S-014 R33): a fresh object (refcount 1)
/// with the default layers as user values; NULL → the fresh empty object
/// (the C's NULL case).
///
/// # Safety
/// `data` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_defaults(data: *mut c_void) -> *mut c_void {
    let ptr = match data_of(data) {
        Some(b) => data_bind(data_get_defaults(&b.objs[0])),
        None => data_bind(ObsData::create()),
    };
    sync_mirrors();
    ptr
}

// ---------------------------------------------------------------------------
// arrays
// ---------------------------------------------------------------------------

/// C `obs_data_array_create()` (S-014 R50): refcount 1, empty.
///
/// # Safety
/// No arguments.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_array_create() -> *mut c_void {
    let ptr = arr_bind(ObsDataArray::create());
    sync_mirrors();
    ptr
}

/// C `obs_data_array_addref(array)` (S-014 R01).
///
/// # Safety
/// `array` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_array_addref(array: *mut c_void) {
    arr_addref(array);
    sync_mirrors();
}

/// C `obs_data_array_release(array)` (S-014 R01): the array dies at zero
/// (releasing its elements).
///
/// # Safety
/// `array` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_array_release(array: *mut c_void) {
    arr_unbind(array);
    sync_mirrors();
}

/// C `obs_data_array_count(array)` (S-014 R50): NULL → 0.
///
/// # Safety
/// `array` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_array_count(array: *mut c_void) -> usize {
    let Some(b) = arr_of(array) else {
        return 0;
    };
    array_count(&b.objs[0])
}

/// C `obs_data_array_item(array, idx)` (S-014 R52): +1 reference to the
/// element (the same object); out of range / NULL → NULL.
///
/// # Safety
/// `array` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_array_item(array: *mut c_void, idx: usize) -> *mut c_void {
    let Some(b) = arr_of(array) else {
        return std::ptr::null_mut();
    };
    let ptr = match array_item(&b.objs[0], idx) {
        Some(o) => data_bind(o),
        None => std::ptr::null_mut(),
    };
    sync_mirrors();
    ptr
}

/// C `obs_data_array_push_back(array, obj)` (S-014 R51): append, taking
/// one reference; NULL array/obj → 0, no push (the C refuses NULLs).
///
/// # Safety
/// Both handles are NULL or live handles of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_array_push_back(array: *mut c_void, obj: *mut c_void) -> usize {
    let (Some(b), Some(o)) = (arr_of_mut(array), data_of(obj)) else {
        return 0;
    };
    let idx = array_push_back(&b.objs[0], &o.objs[0]);
    sync_mirrors();
    idx
}

/// C `obs_data_array_insert(array, idx, obj)` (S-014 R51): insert at
/// `idx` (`idx = count` appends); out-of-range ignored (D6); NULL → no-op.
///
/// # Safety
/// Both handles are NULL or live handles of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_array_insert(array: *mut c_void, idx: usize, obj: *mut c_void) {
    let (Some(b), Some(o)) = (arr_of_mut(array), data_of(obj)) else {
        return;
    };
    array_insert(&b.objs[0], idx, &o.objs[0]);
    sync_mirrors();
}

/// C `obs_data_array_push_back_array(array, array2)` (S-014 R52): append
/// every element of `array2` (references to the same objects); NULL → no-op.
///
/// # Safety
/// Both handles are NULL or live handles of this module (the same handle on
/// both sides is the C's self-append).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_array_push_back_array(array: *mut c_void, array2: *mut c_void) {
    let (Some(b), Some(b2)) = (arr_of(array), arr_of(array2)) else {
        return;
    };
    array_push_back_array(&b.objs[0], &b2.objs[0]);
    sync_mirrors();
}

/// C `obs_data_array_erase(array, idx)` (S-014 R52): remove and release
/// element `idx`; out of range ignored (D6); NULL → no-op.
///
/// # Safety
/// `array` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_array_erase(array: *mut c_void, idx: usize) {
    let Some(b) = arr_of_mut(array) else {
        return;
    };
    array_erase(&b.objs[0], idx);
    sync_mirrors();
}

/// C `obs_data_array_enum(array, cb, param)` (S-014 R53): call `cb` for
/// each element in order; NULL array/callback → no-op (the C's `array &&
/// cb`). The callback sees each element's handle without a net reference
/// change (module docs — the transient box of an unboxed element).
///
/// # Safety
/// `array` is NULL or a live handle of this module; `cb` follows the C
/// `void (*)(obs_data_t *, void *)` contract (the element handle is live
/// for the call; `param` is the caller's).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_array_enum(
    array: *mut c_void,
    cb: DataEnumFn,
    param: *mut c_void,
) {
    let (Some(b), Some(cb)) = (arr_of(array), cb) else {
        return;
    };
    array_enum(&b.objs[0], |e| {
        let rc = e.as_opaque() as usize;
        let existing = with_data_rc(|m| m.get(&rc).copied());
        let (ptr, temp) = match existing {
            Some(addr) => (addr as *mut c_void, false),
            None => (data_bind(e.clone()), true),
        };
        // SAFETY: the C callback contract — `ptr` is a live element handle
        // for the call, `param` is the caller's parameter.
        unsafe { cb(ptr, param) };
        if temp {
            data_unbind(ptr);
        }
    });
    sync_mirrors();
}

// ---------------------------------------------------------------------------
// item iteration (the handle lifecycle)
// ---------------------------------------------------------------------------

/// C `obs_data_first(data)` (S-014 R40): +1 reference to the first item
/// (list order); NULL/empty → NULL.
///
/// # Safety
/// `data` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_first(data: *mut c_void) -> *mut c_void {
    let Some(b) = data_of(data) else {
        return std::ptr::null_mut();
    };
    let Some(h) = data_first(&b.objs[0]) else {
        return std::ptr::null_mut();
    };
    let ptr = item_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_item_byname(data, name)` (S-014 R40): +1 reference to the
/// named item; NULL/missing → NULL (a NULL name is the D2-conforming
/// no-match).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_byname(
    data: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return std::ptr::null_mut();
    };
    let Some(h) = data_item_byname_bytes(&b.objs[0], nm) else {
        return std::ptr::null_mut();
    };
    let ptr = item_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_item_next(item)` (S-014 R40/R41): release the current item
/// reference, acquire the successor; `*item` is the successor's handle or
/// NULL at the end. NULL pointer/handle → false, untouched (the C's
/// `next_null`/`next_nullptr` vectors).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_next(item: *mut *mut c_void) -> bool {
    if item.is_null() {
        return false;
    }
    // SAFETY: `item` is a live slot (checked above).
    let hptr = unsafe { *item };
    let Some(b) = item_of_mut(hptr) else {
        // NULL or unknown handle: no successor (C: `!item || !*item`).
        return false;
    };
    let Some(h) = b.objs.pop() else {
        return false; // a registered box without handles cannot exist
    };
    let mut ho = Some(h);
    let has = data_item_next(&mut ho);
    let result = if has {
        let h = ho.expect("the crate returns the successor with true");
        let new_ptr = item_bind(h);
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item = new_ptr };
        true
    } else {
        // SAFETY: as above.
        unsafe { *item = std::ptr::null_mut() };
        false
    };
    item_finalize(hptr);
    sync_mirrors();
    result
}

/// C `obs_data_item_release(item)` (S-014 R43): release the handle's
/// reference; `*item` is NULL afterwards (the port always clears it).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_release(item: *mut *mut c_void) {
    if item.is_null() {
        return;
    }
    // SAFETY: `item` is a live slot (checked above).
    let hptr = unsafe { *item };
    // SAFETY: as above.
    unsafe { *item = std::ptr::null_mut() };
    let mut ho = item_pop(hptr);
    data_item_release(&mut ho); // the crate's release clears (drops the reference)
    item_finalize(hptr);
    sync_mirrors();
}

/// C `obs_data_item_remove(item)` (S-014 R41): detach the item from its
/// object and release the handle's reference; `*item` is NULL afterwards.
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_remove(item: *mut *mut c_void) {
    if item.is_null() {
        return;
    }
    // SAFETY: `item` is a live slot (checked above).
    let hptr = unsafe { *item };
    // SAFETY: as above.
    unsafe { *item = std::ptr::null_mut() };
    let mut ho = item_pop(hptr);
    data_item_remove(&mut ho); // detach + release
    item_finalize(hptr);
    sync_mirrors();
}

/// C `obs_data_item_gettype(item)` (S-014 R25): the item's type; NULL →
/// OBS_DATA_NULL (0, the C's NULL-item case).
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_gettype(item: *mut c_void) -> u32 {
    let Some(b) = item_of(item) else {
        return 0;
    };
    ty_code(data_item_gettype(&b.objs[0]))
}

/// C `obs_data_item_numtype(item)` (S-014 R25): the number type of the
/// effective value; NULL → OBS_DATA_NUM_INVALID (0).
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_numtype(item: *mut c_void) -> u32 {
    let Some(b) = item_of(item) else {
        return 0;
    };
    numtype_code(data_item_numtype(&b.objs[0]))
}

/// C `obs_data_item_get_name(item)` (S-014 R25): the item name (the
/// C-owned slot; immutable after creation). NULL → NULL.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_name(item: *mut c_void) -> *const c_char {
    let Some(b) = item_of_mut(item) else {
        return std::ptr::null();
    };
    let name = od::api::data_item_get_name_bytes(&b.objs[0]);
    slot_update(&mut b.name, &name)
}

// ---------------------------------------------------------------------------
// the family functions (the 156-export surface; one bridge file per C
// module, the house pattern — the explicit functions below carry the C
// signature, the NULL handling and the crate routing documented in the
// module header. They are written out explicitly (not macro-generated):
// cbindgen parses the source and does not expand macros — the generated
// header would miss every macro-emitted export, the header-diff gate
// catches it)
// ---------------------------------------------------------------------------

// name-based setters (R10–R12)

/// C `obs_data_set_string` (S-014 R10–R12). A NULL value stores the empty string (the C behaviour the `01-scalars` vector pins); NULL handle/name: no-op (the C would dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is NULL or a live NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_string(
    data: *mut c_void,
    name: *const c_char,
    v: *const c_char,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_string_bytes(&b.objs[0], nm, c_bytes(v).unwrap_or(b""));
    sync_mirrors();
}

/// C `obs_data_set_int` (S-014 R10–R12). NULL handle/name: no-op (the C would
/// dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_int(data: *mut c_void, name: *const c_char, v: i64) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_int_bytes(&b.objs[0], nm, v);
    sync_mirrors();
}

/// C `obs_data_set_double` (S-014 R10–R12). NULL handle/name: no-op (the C would
/// dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_double(data: *mut c_void, name: *const c_char, v: f64) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_double_bytes(&b.objs[0], nm, v);
    sync_mirrors();
}

/// C `obs_data_set_bool` (S-014 R10–R12). NULL handle/name: no-op (the C would
/// dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_bool(data: *mut c_void, name: *const c_char, v: bool) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_bool_bytes(&b.objs[0], nm, v);
    sync_mirrors();
}

/// C `obs_data_set_obj` (S-014). A NULL `v` stores a present NULL (R26); NULL handle/name: no-op (the C would dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_obj(data: *mut c_void, name: *const c_char, v: *mut c_void) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_obj_bytes(&b.objs[0], nm, data_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

/// C `obs_data_set_array` (S-014). A NULL `v` stores a present NULL (R26); NULL handle/name: no-op (the C would dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_array(
    data: *mut c_void,
    name: *const c_char,
    v: *mut c_void,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_array_bytes(&b.objs[0], nm, arr_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

/// C `obs_data_set_default_string` (S-014 R10–R12). A NULL value stores the empty string (the C behaviour the `01-scalars` vector pins); NULL handle/name: no-op (the C would dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is NULL or a live NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_string(
    data: *mut c_void,
    name: *const c_char,
    v: *const c_char,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_default_string_bytes(&b.objs[0], nm, c_bytes(v).unwrap_or(b""));
    sync_mirrors();
}

/// C `obs_data_set_default_int` (S-014 R10–R12). NULL handle/name: no-op (the C would
/// dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_int(data: *mut c_void, name: *const c_char, v: i64) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_default_int_bytes(&b.objs[0], nm, v);
    sync_mirrors();
}

/// C `obs_data_set_default_double` (S-014 R10–R12). NULL handle/name: no-op (the C would
/// dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_double(
    data: *mut c_void,
    name: *const c_char,
    v: f64,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_default_double_bytes(&b.objs[0], nm, v);
    sync_mirrors();
}

/// C `obs_data_set_default_bool` (S-014 R10–R12). NULL handle/name: no-op (the C would
/// dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_bool(
    data: *mut c_void,
    name: *const c_char,
    v: bool,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_default_bool_bytes(&b.objs[0], nm, v);
    sync_mirrors();
}

/// C `obs_data_set_default_obj` (S-014). A NULL `v` stores a present NULL (R26); NULL handle/name: no-op (the C would dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_obj(
    data: *mut c_void,
    name: *const c_char,
    v: *mut c_void,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_default_obj_bytes(&b.objs[0], nm, data_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

/// C `obs_data_set_default_array` (S-014). A NULL `v` stores a present NULL (R26); NULL handle/name: no-op (the C would dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_array(
    data: *mut c_void,
    name: *const c_char,
    v: *mut c_void,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_default_array_bytes(&b.objs[0], nm, arr_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

/// C `obs_data_set_autoselect_string` (S-014 R10–R12). A NULL value stores the empty string (the C behaviour the `01-scalars` vector pins); NULL handle/name: no-op (the C would dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is NULL or a live NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_string(
    data: *mut c_void,
    name: *const c_char,
    v: *const c_char,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_autoselect_string_bytes(&b.objs[0], nm, c_bytes(v).unwrap_or(b""));
    sync_mirrors();
}

/// C `obs_data_set_autoselect_int` (S-014 R10–R12). NULL handle/name: no-op (the C would
/// dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_int(
    data: *mut c_void,
    name: *const c_char,
    v: i64,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_autoselect_int_bytes(&b.objs[0], nm, v);
    sync_mirrors();
}

/// C `obs_data_set_autoselect_double` (S-014 R10–R12). NULL handle/name: no-op (the C would
/// dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_double(
    data: *mut c_void,
    name: *const c_char,
    v: f64,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_autoselect_double_bytes(&b.objs[0], nm, v);
    sync_mirrors();
}

/// C `obs_data_set_autoselect_bool` (S-014 R10–R12). NULL handle/name: no-op (the C would
/// dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_bool(
    data: *mut c_void,
    name: *const c_char,
    v: bool,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_autoselect_bool_bytes(&b.objs[0], nm, v);
    sync_mirrors();
}

/// C `obs_data_set_autoselect_obj` (S-014). A NULL `v` stores a present NULL (R26); NULL handle/name: no-op (the C would dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_obj(
    data: *mut c_void,
    name: *const c_char,
    v: *mut c_void,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_autoselect_obj_bytes(&b.objs[0], nm, data_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

/// C `obs_data_set_autoselect_array` (S-014). A NULL `v` stores a present NULL (R26); NULL handle/name: no-op (the C would dereference).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `v` is NULL or a live handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_array(
    data: *mut c_void,
    name: *const c_char,
    v: *mut c_void,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    od::api::data_set_autoselect_array_bytes(&b.objs[0], nm, arr_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

// name-based getters (R20–R26)

/// C `obs_data_get_string` (S-014 R20–R21). NULL handle/name: the empty string (the C `""`); otherwise a C-owned slot, stable while the value text is unchanged.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_string(
    data: *mut c_void,
    name: *const c_char,
) -> *const c_char {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return c"".as_ptr();
    };
    let text = od::api::data_get_string_bytes(&b.objs[0], nm);
    str_slot(b, L_USER, nm, text.as_deref().unwrap_or(b""))
}

/// C `obs_data_get_int` (S-014 R20). NULL handle/name: the zero value.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_int(data: *mut c_void, name: *const c_char) -> i64 {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return 0;
    };
    od::api::data_get_int_bytes(&b.objs[0], nm)
}

/// C `obs_data_get_double` (S-014 R20). NULL handle/name: the zero value.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_double(data: *mut c_void, name: *const c_char) -> f64 {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return 0.0;
    };
    od::api::data_get_double_bytes(&b.objs[0], nm)
}

/// C `obs_data_get_bool` (S-014 R20). NULL handle/name: the zero value.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_bool(data: *mut c_void, name: *const c_char) -> bool {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return false;
    };
    od::api::data_get_bool_bytes(&b.objs[0], nm)
}

/// C `obs_data_get_obj` (S-014). A new handle reference (the C `get` returns one);
/// missing/wrong type: NULL.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_obj(data: *mut c_void, name: *const c_char) -> *mut c_void {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_get_obj_bytes(&b.objs[0], nm) else {
        return std::ptr::null_mut();
    };
    let ptr = data_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_get_array` (S-014). A new handle reference (the C `get` returns one);
/// missing/wrong type: NULL.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_array(data: *mut c_void, name: *const c_char) -> *mut c_void {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_get_array_bytes(&b.objs[0], nm) else {
        return std::ptr::null_mut();
    };
    let ptr = arr_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_get_default_string` (S-014 R20–R21). NULL handle/name: the empty string (the C `""`); otherwise a C-owned slot, stable while the value text is unchanged.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_string(
    data: *mut c_void,
    name: *const c_char,
) -> *const c_char {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return c"".as_ptr();
    };
    let text = od::api::data_get_default_string_bytes(&b.objs[0], nm);
    str_slot(b, L_DEFAULT, nm, text.as_deref().unwrap_or(b""))
}

/// C `obs_data_get_default_int` (S-014 R20). NULL handle/name: the zero value.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_int(data: *mut c_void, name: *const c_char) -> i64 {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return 0;
    };
    od::api::data_get_default_int_bytes(&b.objs[0], nm)
}

/// C `obs_data_get_default_double` (S-014 R20). NULL handle/name: the zero value.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_double(
    data: *mut c_void,
    name: *const c_char,
) -> f64 {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return 0.0;
    };
    od::api::data_get_default_double_bytes(&b.objs[0], nm)
}

/// C `obs_data_get_default_bool` (S-014 R20). NULL handle/name: the zero value.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_bool(data: *mut c_void, name: *const c_char) -> bool {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return false;
    };
    od::api::data_get_default_bool_bytes(&b.objs[0], nm)
}

/// C `obs_data_get_default_obj` (S-014). A new handle reference (the C `get` returns one);
/// missing/wrong type: NULL.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_obj(
    data: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_get_default_obj_bytes(&b.objs[0], nm) else {
        return std::ptr::null_mut();
    };
    let ptr = data_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_get_default_array` (S-014). A new handle reference (the C `get` returns one);
/// missing/wrong type: NULL.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_array(
    data: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_get_default_array_bytes(&b.objs[0], nm) else {
        return std::ptr::null_mut();
    };
    let ptr = arr_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_get_autoselect_string` (S-014 R20–R21). NULL handle/name: the empty string (the C `""`); otherwise a C-owned slot, stable while the value text is unchanged.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_string(
    data: *mut c_void,
    name: *const c_char,
) -> *const c_char {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return c"".as_ptr();
    };
    let text = od::api::data_get_autoselect_string_bytes(&b.objs[0], nm);
    str_slot(b, L_AUTOSELECT, nm, text.as_deref().unwrap_or(b""))
}

/// C `obs_data_get_autoselect_int` (S-014 R20). NULL handle/name: the zero value.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_int(
    data: *mut c_void,
    name: *const c_char,
) -> i64 {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return 0;
    };
    od::api::data_get_autoselect_int_bytes(&b.objs[0], nm)
}

/// C `obs_data_get_autoselect_double` (S-014 R20). NULL handle/name: the zero value.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_double(
    data: *mut c_void,
    name: *const c_char,
) -> f64 {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return 0.0;
    };
    od::api::data_get_autoselect_double_bytes(&b.objs[0], nm)
}

/// C `obs_data_get_autoselect_bool` (S-014 R20). NULL handle/name: the zero value.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_bool(
    data: *mut c_void,
    name: *const c_char,
) -> bool {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return false;
    };
    od::api::data_get_autoselect_bool_bytes(&b.objs[0], nm)
}

/// C `obs_data_get_autoselect_obj` (S-014). A new handle reference (the C `get` returns one);
/// missing/wrong type: NULL.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_obj(
    data: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_get_autoselect_obj_bytes(&b.objs[0], nm) else {
        return std::ptr::null_mut();
    };
    let ptr = data_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_get_autoselect_array` (S-014). A new handle reference (the C `get` returns one);
/// missing/wrong type: NULL.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_array(
    data: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_get_autoselect_array_bytes(&b.objs[0], nm) else {
        return std::ptr::null_mut();
    };
    let ptr = arr_bind(h);
    sync_mirrors();
    ptr
}

// has/unset per layer (R23/R24/R30)

/// C `obs_data_has_user_value` (S-014 R23/R24). NULL handle/name: false.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_has_user_value(data: *mut c_void, name: *const c_char) -> bool {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return false;
    };
    od::api::data_has_user_value_bytes(&b.objs[0], nm)
}

/// C `obs_data_has_default_value` (S-014 R23/R24). NULL handle/name: false.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_has_default_value(
    data: *mut c_void,
    name: *const c_char,
) -> bool {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return false;
    };
    od::api::data_has_default_value_bytes(&b.objs[0], nm)
}

/// C `obs_data_has_autoselect_value` (S-014 R23/R24). NULL handle/name: false.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_has_autoselect_value(
    data: *mut c_void,
    name: *const c_char,
) -> bool {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return false;
    };
    od::api::data_has_autoselect_value_bytes(&b.objs[0], nm)
}

/// C `obs_data_unset_user_value` (S-014 R30). NULL handle/name: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_unset_user_value(data: *mut c_void, name: *const c_char) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    od::api::data_unset_user_value_bytes(&b.objs[0], nm);
    sync_mirrors();
}

/// C `obs_data_unset_default_value` (S-014 R30). NULL handle/name: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_unset_default_value(data: *mut c_void, name: *const c_char) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    od::api::data_unset_default_value_bytes(&b.objs[0], nm);
    sync_mirrors();
}

/// C `obs_data_unset_autoselect_value` (S-014 R30). NULL handle/name: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_unset_autoselect_value(data: *mut c_void, name: *const c_char) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    od::api::data_unset_autoselect_value_bytes(&b.objs[0], nm);
    sync_mirrors();
}

// item-level setters (R13)

/// C `obs_data_item_set_string` (S-014 R13). A NULL value stores the empty string; NULL item pointer/handle: no-op (C: `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_string(item: *mut *mut c_void, v: *const c_char) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_string_bytes(&b.objs[0], c_bytes(v).unwrap_or(b""));
    sync_mirrors();
}

/// C `obs_data_item_set_int` (S-014 R13). NULL item pointer/handle: no-op (C:
/// `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_int(item: *mut *mut c_void, v: i64) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_int(&b.objs[0], v);
    sync_mirrors();
}

/// C `obs_data_item_set_double` (S-014 R13). NULL item pointer/handle: no-op (C:
/// `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_double(item: *mut *mut c_void, v: f64) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_double(&b.objs[0], v);
    sync_mirrors();
}

/// C `obs_data_item_set_bool` (S-014 R13). NULL item pointer/handle: no-op (C:
/// `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_bool(item: *mut *mut c_void, v: bool) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_bool(&b.objs[0], v);
    sync_mirrors();
}

/// C `obs_data_item_set_obj` (S-014 R13). A NULL `v` stores a present NULL (R26); NULL item pointer/handle: no-op.
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is NULL or a live
/// handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_obj(item: *mut *mut c_void, v: *mut c_void) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_obj(&b.objs[0], data_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

/// C `obs_data_item_set_array` (S-014 R13). A NULL `v` stores a present NULL (R26); NULL item pointer/handle: no-op.
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is NULL or a live
/// handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_array(item: *mut *mut c_void, v: *mut c_void) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_array(&b.objs[0], arr_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

/// C `obs_data_item_set_default_string` (S-014 R13). A NULL value stores the empty string; NULL item pointer/handle: no-op (C: `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_default_string(
    item: *mut *mut c_void,
    v: *const c_char,
) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_default_string_bytes(&b.objs[0], c_bytes(v).unwrap_or(b""));
    sync_mirrors();
}

/// C `obs_data_item_set_default_int` (S-014 R13). NULL item pointer/handle: no-op (C:
/// `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_default_int(item: *mut *mut c_void, v: i64) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_default_int(&b.objs[0], v);
    sync_mirrors();
}

/// C `obs_data_item_set_default_double` (S-014 R13). NULL item pointer/handle: no-op (C:
/// `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_default_double(item: *mut *mut c_void, v: f64) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_default_double(&b.objs[0], v);
    sync_mirrors();
}

/// C `obs_data_item_set_default_bool` (S-014 R13). NULL item pointer/handle: no-op (C:
/// `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_default_bool(item: *mut *mut c_void, v: bool) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_default_bool(&b.objs[0], v);
    sync_mirrors();
}

/// C `obs_data_item_set_default_obj` (S-014 R13). A NULL `v` stores a present NULL (R26); NULL item pointer/handle: no-op.
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is NULL or a live
/// handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_default_obj(item: *mut *mut c_void, v: *mut c_void) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_default_obj(&b.objs[0], data_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

/// C `obs_data_item_set_default_array` (S-014 R13). A NULL `v` stores a present NULL (R26); NULL item pointer/handle: no-op.
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is NULL or a live
/// handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_default_array(item: *mut *mut c_void, v: *mut c_void) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_default_array(&b.objs[0], arr_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

/// C `obs_data_item_set_autoselect_string` (S-014 R13). A NULL value stores the empty string; NULL item pointer/handle: no-op (C: `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is NULL or a live
/// NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_autoselect_string(
    item: *mut *mut c_void,
    v: *const c_char,
) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_autoselect_string_bytes(&b.objs[0], c_bytes(v).unwrap_or(b""));
    sync_mirrors();
}

/// C `obs_data_item_set_autoselect_int` (S-014 R13). NULL item pointer/handle: no-op (C:
/// `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_autoselect_int(item: *mut *mut c_void, v: i64) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_autoselect_int(&b.objs[0], v);
    sync_mirrors();
}

/// C `obs_data_item_set_autoselect_double` (S-014 R13). NULL item pointer/handle: no-op (C:
/// `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_autoselect_double(item: *mut *mut c_void, v: f64) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_autoselect_double(&b.objs[0], v);
    sync_mirrors();
}

/// C `obs_data_item_set_autoselect_bool` (S-014 R13). NULL item pointer/handle: no-op (C:
/// `!p_item || !*p_item`).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is a live C value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_autoselect_bool(item: *mut *mut c_void, v: bool) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_autoselect_bool(&b.objs[0], v);
    sync_mirrors();
}

/// C `obs_data_item_set_autoselect_obj` (S-014 R13). A NULL `v` stores a present NULL (R26); NULL item pointer/handle: no-op.
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is NULL or a live
/// handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_autoselect_obj(item: *mut *mut c_void, v: *mut c_void) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_autoselect_obj(&b.objs[0], data_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

/// C `obs_data_item_set_autoselect_array` (S-014 R13). A NULL `v` stores a present NULL (R26); NULL item pointer/handle: no-op.
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module
/// (whose `*item` is NULL or a live item handle); `v` is NULL or a live
/// handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_autoselect_array(
    item: *mut *mut c_void,
    v: *mut c_void,
) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    od::api::data_item_set_autoselect_array(&b.objs[0], arr_of(v).map(|b| &b.objs[0]));
    sync_mirrors();
}

// item-level getters

/// C `obs_data_item_get_string` (S-014). NULL item: the empty string; otherwise the C-owned
/// slot of this getter family.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_string(item: *mut c_void) -> *const c_char {
    let Some(b) = item_of_mut(item) else {
        return c"".as_ptr();
    };
    let text = od::api::data_item_get_string_bytes(&b.objs[0]);
    slot_update(&mut b.strings[0], text.as_deref().unwrap_or(b""))
}

/// C `obs_data_item_get_int` (S-014). NULL item: the zero value.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_int(item: *mut c_void) -> i64 {
    let Some(b) = item_of(item) else {
        return 0;
    };
    od::api::data_item_get_int(&b.objs[0])
}

/// C `obs_data_item_get_double` (S-014). NULL item: the zero value.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_double(item: *mut c_void) -> f64 {
    let Some(b) = item_of(item) else {
        return 0.0;
    };
    od::api::data_item_get_double(&b.objs[0])
}

/// C `obs_data_item_get_bool` (S-014). NULL item: the zero value.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_bool(item: *mut c_void) -> bool {
    let Some(b) = item_of(item) else {
        return false;
    };
    od::api::data_item_get_bool(&b.objs[0])
}

/// C `obs_data_item_get_obj` (S-014). A new handle reference (the C `get` returns one);
/// NULL item or missing layer: NULL.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_obj(item: *mut c_void) -> *mut c_void {
    let Some(b) = item_of(item) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_item_get_obj(&b.objs[0]) else {
        return std::ptr::null_mut();
    };
    let ptr = data_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_item_get_array` (S-014). A new handle reference (the C `get` returns one);
/// NULL item or missing layer: NULL.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_array(item: *mut c_void) -> *mut c_void {
    let Some(b) = item_of(item) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_item_get_array(&b.objs[0]) else {
        return std::ptr::null_mut();
    };
    let ptr = arr_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_item_get_default_string` (S-014). NULL item: the empty string; otherwise the C-owned
/// slot of this getter family.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_default_string(item: *mut c_void) -> *const c_char {
    let Some(b) = item_of_mut(item) else {
        return c"".as_ptr();
    };
    let text = od::api::data_item_get_default_string_bytes(&b.objs[0]);
    slot_update(&mut b.strings[1], text.as_deref().unwrap_or(b""))
}

/// C `obs_data_item_get_default_int` (S-014). NULL item: the zero value.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_default_int(item: *mut c_void) -> i64 {
    let Some(b) = item_of(item) else {
        return 0;
    };
    od::api::data_item_get_default_int(&b.objs[0])
}

/// C `obs_data_item_get_default_double` (S-014). NULL item: the zero value.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_default_double(item: *mut c_void) -> f64 {
    let Some(b) = item_of(item) else {
        return 0.0;
    };
    od::api::data_item_get_default_double(&b.objs[0])
}

/// C `obs_data_item_get_default_bool` (S-014). NULL item: the zero value.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_default_bool(item: *mut c_void) -> bool {
    let Some(b) = item_of(item) else {
        return false;
    };
    od::api::data_item_get_default_bool(&b.objs[0])
}

/// C `obs_data_item_get_default_obj` (S-014). A new handle reference (the C `get` returns one);
/// NULL item or missing layer: NULL.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_default_obj(item: *mut c_void) -> *mut c_void {
    let Some(b) = item_of(item) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_item_get_default_obj(&b.objs[0]) else {
        return std::ptr::null_mut();
    };
    let ptr = data_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_item_get_default_array` (S-014). A new handle reference (the C `get` returns one);
/// NULL item or missing layer: NULL.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_default_array(item: *mut c_void) -> *mut c_void {
    let Some(b) = item_of(item) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_item_get_default_array(&b.objs[0]) else {
        return std::ptr::null_mut();
    };
    let ptr = arr_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_item_get_autoselect_string` (S-014). NULL item: the empty string; otherwise the C-owned
/// slot of this getter family.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_autoselect_string(item: *mut c_void) -> *const c_char {
    let Some(b) = item_of_mut(item) else {
        return c"".as_ptr();
    };
    let text = od::api::data_item_get_autoselect_string_bytes(&b.objs[0]);
    slot_update(&mut b.strings[2], text.as_deref().unwrap_or(b""))
}

/// C `obs_data_item_get_autoselect_int` (S-014). NULL item: the zero value.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_autoselect_int(item: *mut c_void) -> i64 {
    let Some(b) = item_of(item) else {
        return 0;
    };
    od::api::data_item_get_autoselect_int(&b.objs[0])
}

/// C `obs_data_item_get_autoselect_double` (S-014). NULL item: the zero value.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_autoselect_double(item: *mut c_void) -> f64 {
    let Some(b) = item_of(item) else {
        return 0.0;
    };
    od::api::data_item_get_autoselect_double(&b.objs[0])
}

/// C `obs_data_item_get_autoselect_bool` (S-014). NULL item: the zero value.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_autoselect_bool(item: *mut c_void) -> bool {
    let Some(b) = item_of(item) else {
        return false;
    };
    od::api::data_item_get_autoselect_bool(&b.objs[0])
}

/// C `obs_data_item_get_autoselect_obj` (S-014). A new handle reference (the C `get` returns one);
/// NULL item or missing layer: NULL.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_autoselect_obj(item: *mut c_void) -> *mut c_void {
    let Some(b) = item_of(item) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_item_get_autoselect_obj(&b.objs[0]) else {
        return std::ptr::null_mut();
    };
    let ptr = data_bind(h);
    sync_mirrors();
    ptr
}

/// C `obs_data_item_get_autoselect_array` (S-014). A new handle reference (the C `get` returns one);
/// NULL item or missing layer: NULL.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_autoselect_array(item: *mut c_void) -> *mut c_void {
    let Some(b) = item_of(item) else {
        return std::ptr::null_mut();
    };
    let Some(h) = od::api::data_item_get_autoselect_array(&b.objs[0]) else {
        return std::ptr::null_mut();
    };
    let ptr = arr_bind(h);
    sync_mirrors();
    ptr
}

// item has/unset per layer (R24/R30)

/// C `obs_data_item_has_user_value` (S-014 R24). NULL item: false.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_has_user_value(item: *mut c_void) -> bool {
    let Some(b) = item_of(item) else {
        return false;
    };
    od::api::data_item_has_user_value(&b.objs[0])
}

/// C `obs_data_item_has_default_value` (S-014 R24). NULL item: false.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_has_default_value(item: *mut c_void) -> bool {
    let Some(b) = item_of(item) else {
        return false;
    };
    od::api::data_item_has_default_value(&b.objs[0])
}

/// C `obs_data_item_has_autoselect_value` (S-014 R24). NULL item: false.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_has_autoselect_value(item: *mut c_void) -> bool {
    let Some(b) = item_of(item) else {
        return false;
    };
    od::api::data_item_has_autoselect_value(&b.objs[0])
}

/// C `obs_data_item_unset_user_value` (S-014 R30). NULL item: no-op.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_unset_user_value(item: *mut c_void) {
    let Some(b) = item_of(item) else {
        return;
    };
    od::api::data_item_unset_user_value(&b.objs[0]);
    sync_mirrors();
}

/// C `obs_data_item_unset_default_value` (S-014 R30). NULL item: no-op.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_unset_default_value(item: *mut c_void) {
    let Some(b) = item_of(item) else {
        return;
    };
    od::api::data_item_unset_default_value(&b.objs[0]);
    sync_mirrors();
}

/// C `obs_data_item_unset_autoselect_value` (S-014 R30). NULL item: no-op.
///
/// # Safety
/// `item` is NULL or a live item handle of this module.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_unset_autoselect_value(item: *mut c_void) {
    let Some(b) = item_of(item) else {
        return;
    };
    od::api::data_item_unset_autoselect_value(&b.objs[0]);
    sync_mirrors();
}

// vec/quat helpers (R60–R61)

/// C `obs_data_set_vec2` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_vec2(
    data: *mut c_void,
    name: *const c_char,
    val: *const Vec2,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_vec2_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_default_vec2` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_vec2(
    data: *mut c_void,
    name: *const c_char,
    val: *const Vec2,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_default_vec2_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_autoselect_vec2` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_vec2(
    data: *mut c_void,
    name: *const c_char,
    val: *const Vec2,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_autoselect_vec2_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_vec3` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_vec3(
    data: *mut c_void,
    name: *const c_char,
    val: *const Vec3,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_vec3_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_default_vec3` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_vec3(
    data: *mut c_void,
    name: *const c_char,
    val: *const Vec3,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_default_vec3_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_autoselect_vec3` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_vec3(
    data: *mut c_void,
    name: *const c_char,
    val: *const Vec3,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_autoselect_vec3_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_vec4` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_vec4(
    data: *mut c_void,
    name: *const c_char,
    val: *const Vec4,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_vec4_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_default_vec4` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_vec4(
    data: *mut c_void,
    name: *const c_char,
    val: *const Vec4,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_default_vec4_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_autoselect_vec4` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_vec4(
    data: *mut c_void,
    name: *const c_char,
    val: *const Vec4,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_autoselect_vec4_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_quat` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_quat(
    data: *mut c_void,
    name: *const c_char,
    val: *const Quat,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_quat_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_default_quat` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_quat(
    data: *mut c_void,
    name: *const c_char,
    val: *const Quat,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_default_quat_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_set_autoselect_quat` (S-014 R60). NULL handle/name/struct: no-op.
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct of this layout.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_quat(
    data: *mut c_void,
    name: *const c_char,
    val: *const Quat,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    // SAFETY: `val` is a live C struct of this layout (the C contract; a
    // NULL was rejected above).
    let Some(val) = (unsafe { val.as_ref() }) else {
        return;
    };
    od::api::data_set_autoselect_quat_bytes(&b.objs[0], nm, val);
    sync_mirrors();
}

/// C `obs_data_get_vec2` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_vec2(data: *mut c_void, name: *const c_char, val: *mut Vec2) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    let mut out = Vec2 { x: 0.0, y: 0.0 };
    if od::api::data_get_vec2_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_default_vec2` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_vec2(
    data: *mut c_void,
    name: *const c_char,
    val: *mut Vec2,
) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    let mut out = Vec2 { x: 0.0, y: 0.0 };
    if od::api::data_get_default_vec2_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_autoselect_vec2` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_vec2(
    data: *mut c_void,
    name: *const c_char,
    val: *mut Vec2,
) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    let mut out = Vec2 { x: 0.0, y: 0.0 };
    if od::api::data_get_autoselect_vec2_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_vec3` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_vec3(data: *mut c_void, name: *const c_char, val: *mut Vec3) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    // C: the success path writes ONLY x/y/z and the missing path writes
    // nothing — seed the crate value from the caller's struct so the `w`
    // lane (and the whole out-param when the member is missing) survives
    // (the fps fix pattern; bug review round 1 BUG 1).
    let mut out = if val.is_null() {
        Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        }
    } else {
        // SAFETY: `val` is a live C out struct (checked below).
        unsafe { *val }
    };
    if od::api::data_get_vec3_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_default_vec3` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_vec3(
    data: *mut c_void,
    name: *const c_char,
    val: *mut Vec3,
) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    // C: the success path writes ONLY x/y/z and the missing path writes
    // nothing — seed the crate value from the caller's struct so the `w`
    // lane (and the whole out-param when the member is missing) survives
    // (the fps fix pattern; bug review round 1 BUG 1).
    let mut out = if val.is_null() {
        Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        }
    } else {
        // SAFETY: `val` is a live C out struct (checked below).
        unsafe { *val }
    };
    if od::api::data_get_default_vec3_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_autoselect_vec3` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_vec3(
    data: *mut c_void,
    name: *const c_char,
    val: *mut Vec3,
) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    // C: the success path writes ONLY x/y/z and the missing path writes
    // nothing — seed the crate value from the caller's struct so the `w`
    // lane (and the whole out-param when the member is missing) survives
    // (the fps fix pattern; bug review round 1 BUG 1).
    let mut out = if val.is_null() {
        Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 0.0,
        }
    } else {
        // SAFETY: `val` is a live C out struct (checked below).
        unsafe { *val }
    };
    if od::api::data_get_autoselect_vec3_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_vec4` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_vec4(data: *mut c_void, name: *const c_char, val: *mut Vec4) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    let mut out = Vec4 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };
    if od::api::data_get_vec4_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_default_vec4` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_vec4(
    data: *mut c_void,
    name: *const c_char,
    val: *mut Vec4,
) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    let mut out = Vec4 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };
    if od::api::data_get_default_vec4_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_autoselect_vec4` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_vec4(
    data: *mut c_void,
    name: *const c_char,
    val: *mut Vec4,
) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    let mut out = Vec4 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };
    if od::api::data_get_autoselect_vec4_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_quat` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_quat(data: *mut c_void, name: *const c_char, val: *mut Quat) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    let mut out = Quat {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };
    if od::api::data_get_quat_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_default_quat` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_quat(
    data: *mut c_void,
    name: *const c_char,
    val: *mut Quat,
) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    let mut out = Quat {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };
    if od::api::data_get_default_quat_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}

/// C `obs_data_get_autoselect_quat` (S-014 R61). Missing object: the out struct untouched (C
/// returns early).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `val` is NULL or a live C struct out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_quat(
    data: *mut c_void,
    name: *const c_char,
    val: *mut Quat,
) {
    let (Some(b), Some(nm)) = (data_of(data), c_bytes(name)) else {
        return;
    };
    let mut out = Quat {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 0.0,
    };
    if od::api::data_get_autoselect_quat_bytes(&b.objs[0], nm, &mut out) && !val.is_null() {
        // SAFETY: `val` is a live C out struct (checked above).
        unsafe { *val = out };
    }
}
// ---------------------------------------------------------------------------
// frames-per-second helpers (R65–R66)
// ---------------------------------------------------------------------------

/// C `obs_data_set_frames_per_second(data, name, fps, option)` (S-014
/// R65).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `fps` is a live C struct; `option` is NULL or a
/// live NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_frames_per_second(
    data: *mut c_void,
    name: *const c_char,
    fps: MediaFramesPerSecond,
    option: *const c_char,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    let opt = c_bytes(option);
    data_set_frames_per_second_bytes(&b.objs[0], nm, (fps.numerator, fps.denominator), opt);
    sync_mirrors();
}

/// C `obs_data_set_default_frames_per_second(data, name, fps, option)`
/// (S-014 R65).
///
/// # Safety
/// As [`obs_data_set_frames_per_second`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_default_frames_per_second(
    data: *mut c_void,
    name: *const c_char,
    fps: MediaFramesPerSecond,
    option: *const c_char,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    let opt = c_bytes(option);
    data_set_default_frames_per_second_bytes(&b.objs[0], nm, (fps.numerator, fps.denominator), opt);
    sync_mirrors();
}

/// C `obs_data_set_autoselect_frames_per_second(data, name, fps, option)`
/// (S-014 R65).
///
/// # Safety
/// As [`obs_data_set_frames_per_second`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_set_autoselect_frames_per_second(
    data: *mut c_void,
    name: *const c_char,
    fps: MediaFramesPerSecond,
    option: *const c_char,
) {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return;
    };
    let opt = c_bytes(option);
    data_set_autoselect_frames_per_second_bytes(
        &b.objs[0],
        nm,
        (fps.numerator, fps.denominator),
        opt,
    );
    sync_mirrors();
}

/// C `obs_data_get_frames_per_second(data, name, fps, option)` (S-014
/// R66): the effective object's fps; `option` non-NULL requests the option
/// string (the module-docs scratch law).
///
/// # Safety
/// `data` is NULL or a live handle of this module; `name` is NULL or a live
/// NUL-terminated string; `fps` is NULL or a live C struct out parameter;
/// `option` is NULL or a live `const char **` out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_frames_per_second(
    data: *mut c_void,
    name: *const c_char,
    fps: *mut MediaFramesPerSecond,
    option: *mut *const c_char,
) -> bool {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return false;
    };
    fps_get_c(
        b,
        od::api::data_get_frames_per_second_bytes,
        nm,
        fps,
        option,
    )
}

/// C `obs_data_get_default_frames_per_second(data, name, fps, option)`
/// (S-014 R66): the default-layer object's fps.
///
/// # Safety
/// As [`obs_data_get_frames_per_second`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_default_frames_per_second(
    data: *mut c_void,
    name: *const c_char,
    fps: *mut MediaFramesPerSecond,
    option: *mut *const c_char,
) -> bool {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return false;
    };
    fps_get_c(
        b,
        od::api::data_get_default_frames_per_second_bytes,
        nm,
        fps,
        option,
    )
}

/// C `obs_data_get_autoselect_frames_per_second(data, name, fps, option)`
/// (S-014 R66): the autoselect-layer object's fps.
///
/// # Safety
/// As [`obs_data_get_frames_per_second`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_get_autoselect_frames_per_second(
    data: *mut c_void,
    name: *const c_char,
    fps: *mut MediaFramesPerSecond,
    option: *mut *const c_char,
) -> bool {
    let (Some(b), Some(nm)) = (data_of_mut(data), c_bytes(name)) else {
        return false;
    };
    fps_get_c(
        b,
        od::api::data_get_autoselect_frames_per_second_bytes,
        nm,
        fps,
        option,
    )
}

/// C `obs_data_item_set_frames_per_second(item, fps, option)` (S-014
/// R65/R13).
///
/// # Safety
/// `item` is NULL or points to a live item-handle slot of this module;
/// `fps` is a live C struct; `option` is NULL or a live NUL-terminated
/// string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_frames_per_second(
    item: *mut *mut c_void,
    fps: MediaFramesPerSecond,
    option: *const c_char,
) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    let opt = c_bytes(option);
    data_item_set_frames_per_second(&b.objs[0], (fps.numerator, fps.denominator), opt);
    sync_mirrors();
}

/// C `obs_data_item_set_default_frames_per_second(item, fps, option)`
/// (S-014 R65/R13).
///
/// # Safety
/// As [`obs_data_item_set_frames_per_second`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_default_frames_per_second(
    item: *mut *mut c_void,
    fps: MediaFramesPerSecond,
    option: *const c_char,
) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    let opt = c_bytes(option);
    data_item_set_default_frames_per_second(&b.objs[0], (fps.numerator, fps.denominator), opt);
    sync_mirrors();
}

/// C `obs_data_item_set_autoselect_frames_per_second(item, fps, option)`
/// (S-014 R65/R13).
///
/// # Safety
/// As [`obs_data_item_set_frames_per_second`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_set_autoselect_frames_per_second(
    item: *mut *mut c_void,
    fps: MediaFramesPerSecond,
    option: *const c_char,
) {
    let hptr = if item.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `item` is a live slot (checked above).
        unsafe { *item }
    };
    let Some(b) = item_of_mut(hptr) else {
        return;
    };
    let opt = c_bytes(option);
    data_item_set_autoselect_frames_per_second(&b.objs[0], (fps.numerator, fps.denominator), opt);
    sync_mirrors();
}

/// C `obs_data_item_get_frames_per_second(item, fps, option)` (S-014
/// R66): the item's effective object's fps.
///
/// # Safety
/// `item` is NULL or a live item handle of this module; `fps` is NULL or a
/// live C struct out parameter; `option` is NULL or a live `const char **`
/// out parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_frames_per_second(
    item: *mut c_void,
    fps: *mut MediaFramesPerSecond,
    option: *mut *const c_char,
) -> bool {
    let Some(b) = item_of_mut(item) else {
        return false;
    };
    fps_get_item_c(b, od::api::data_item_get_frames_per_second, fps, option)
}

/// C `obs_data_item_get_default_frames_per_second(item, fps, option)`
/// (S-014 R66): the item's default-layer object's fps.
///
/// # Safety
/// As [`obs_data_item_get_frames_per_second`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_default_frames_per_second(
    item: *mut c_void,
    fps: *mut MediaFramesPerSecond,
    option: *mut *const c_char,
) -> bool {
    let Some(b) = item_of_mut(item) else {
        return false;
    };
    fps_get_item_c(
        b,
        od::api::data_item_get_default_frames_per_second,
        fps,
        option,
    )
}

/// C `obs_data_item_get_autoselect_frames_per_second(item, fps, option)`
/// (S-014 R66): the item's autoselect-layer object's fps.
///
/// # Safety
/// As [`obs_data_item_get_frames_per_second`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_data_item_get_autoselect_frames_per_second(
    item: *mut c_void,
    fps: *mut MediaFramesPerSecond,
    option: *mut *const c_char,
) -> bool {
    let Some(b) = item_of_mut(item) else {
        return false;
    };
    fps_get_item_c(
        b,
        od::api::data_item_get_autoselect_frames_per_second,
        fps,
        option,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LogHandler, base_set_log_handler};
    use std::ffi::CString;
    use std::path::PathBuf;

    /// The global registries + the [`sync_mirrors`] walk make the bridge
    /// single-threaded per process (the C flow contract); the tests
    /// serialize on this lock so the walk never races another test's `Rc`
    /// activity (the crate-wide `LOG_HANDLER_LOCK` fence pattern of
    /// lib.rs).
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    fn dir(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("obs_ffi_abi_data_{label}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The offset-0 refcount mirror of a handle (the field the conformance
    /// runner's `refs`/`a_refs`/`item_refs` commands read).
    fn data_ref(ptr: *mut c_void) -> c_long {
        // SAFETY: ptr is a live box handle of this module.
        unsafe { (*(ptr as *const CData)).refcount.get() }
    }
    fn arr_ref(ptr: *mut c_void) -> c_long {
        // SAFETY: ptr is a live box handle of this module.
        unsafe { (*(ptr as *const CArr)).refcount.get() }
    }
    fn item_ref(ptr: *mut c_void) -> c_long {
        // SAFETY: ptr is a live box handle of this module.
        unsafe { (*(ptr as *const CItem)).refcount.get() }
    }

    // The 04-refcounts shape through the C surface: the counts are the
    // C-observed ones (the P1-26.1 mirror test pins them in the crate;
    // this pins them through the bridge's mirror field).
    #[test]
    fn handle_identity_and_refcount_mirror() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: every handle is live for the call and released below.
        unsafe {
            let a = obs_data_create();
            let o = obs_data_create();
            obs_data_set_int(o, c("x").as_ptr(), 1);
            assert_eq!(data_ref(o), 1, "create returns count 1");

            obs_data_set_obj(a, c("sub").as_ptr(), o);
            assert_eq!(data_ref(o), 2, "set_obj takes its own reference");

            let o2 = obs_data_get_obj(a, c("sub").as_ptr());
            assert_eq!(o2, o, "the same object is the same handle (same)");
            assert_eq!(data_ref(o), 3);
            obs_data_release(o2);
            assert_eq!(data_ref(o), 2);

            // the caller drops its handle; the container keeps it alive
            obs_data_release(o);
            let o3 = obs_data_get_obj(a, c("sub").as_ptr());
            assert!(!o3.is_null());
            assert_eq!(data_ref(o3), 2, "container layer + o3");
            obs_data_release(o3);

            // replacing a value releases the old object
            let p = obs_data_create();
            obs_data_set_obj(a, c("sub").as_ptr(), p);
            assert_eq!(data_ref(p), 2);
            obs_data_set_obj(a, c("sub").as_ptr(), std::ptr::null_mut());
            assert_eq!(data_ref(p), 1, "replacing with NULL releases too");

            // addref
            obs_data_addref(p);
            assert_eq!(data_ref(p), 2);
            obs_data_release(p);
            assert_eq!(data_ref(p), 1);

            // arrays are counted the same way
            let ar = obs_data_array_create();
            assert_eq!(arr_ref(ar), 1);
            obs_data_set_array(a, c("list").as_ptr(), ar);
            assert_eq!(arr_ref(ar), 2);
            let got = obs_data_get_array(a, c("list").as_ptr());
            assert_eq!(got, ar, "the same array is the same handle");
            assert_eq!(arr_ref(ar), 3);
            obs_data_array_release(got);
            assert_eq!(arr_ref(ar), 2);

            // pushing into an array takes a reference
            let e1 = obs_data_create();
            assert_eq!(obs_data_array_push_back(ar, e1), 0);
            assert_eq!(data_ref(e1), 2, "R04: push takes a reference");
            let e1b = obs_data_array_item(ar, 0);
            assert_eq!(e1b, e1);
            assert_eq!(data_ref(e1), 3);
            obs_data_release(e1b);
            obs_data_release(e1); // the array keeps e1 alive (its box died with the last handle reference)
            obs_data_array_release(ar);
            obs_data_release(a);
        }
    }

    #[test]
    fn string_slot_stability() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: every handle is live for the call and released below.
        unsafe {
            let a = obs_data_create();
            obs_data_set_string(a, c("s").as_ptr(), c("hello").as_ptr());
            let p1 = obs_data_get_string(a, c("s").as_ptr());
            let p2 = obs_data_get_string(a, c("s").as_ptr());
            assert_eq!(p1, p2, "the same pointer while the value is unchanged");
            assert_eq!(CStr::from_ptr(p1).to_bytes(), b"hello");

            obs_data_set_string(a, c("s").as_ptr(), c("world").as_ptr());
            let p3 = obs_data_get_string(a, c("s").as_ptr());
            assert_eq!(CStr::from_ptr(p3).to_bytes(), b"world");

            // unset refreshes the slot to the zero value (never dangling)
            obs_data_unset_user_value(a, c("s").as_ptr());
            let p4 = obs_data_get_string(a, c("s").as_ptr());
            assert_eq!(CStr::from_ptr(p4).to_bytes(), b"");

            // the 01-scalars case: a NULL value stores the empty string
            obs_data_set_string(a, c("n").as_ptr(), std::ptr::null());
            assert_eq!(
                CStr::from_ptr(obs_data_get_string(a, c("n").as_ptr())).to_bytes(),
                b""
            );
            assert!(obs_data_has_user_value(a, c("n").as_ptr()));
            obs_data_release(a);
        }
    }

    // The P1-24.3 contract through the C surface: the json output of the
    // bridge is the crate's (byte-identical to the C reference) and
    // `save_json` writes exactly those bytes.
    #[test]
    fn json_byte_identity_via_c_surface() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: every handle is live for the call and released below.
        unsafe {
            let a = obs_data_create();
            obs_data_set_string(a, c("s").as_ptr(), c("hello").as_ptr());
            obs_data_set_int(a, c("i").as_ptr(), 42);
            obs_data_set_double(a, c("d").as_ptr(), 2.5);
            obs_data_set_bool(a, c("b").as_ptr(), true);
            let sub = obs_data_create();
            obs_data_set_int(sub, c("n").as_ptr(), 1);
            obs_data_set_obj(a, c("o").as_ptr(), sub);
            let ar = obs_data_array_create();
            obs_data_array_push_back(ar, sub);
            obs_data_set_array(a, c("ar").as_ptr(), ar);

            let raw = data_of(a).expect("live handle").objs[0].clone();
            // the exact C form (the vector-12 shape)
            let expect = r#"{"s":"hello","i":42,"d":2.5,"b":true,"o":{"n":1},"ar":[{"n":1}]}"#;
            let j = CStr::from_ptr(obs_data_get_json(a)).to_bytes().to_vec();
            assert_eq!(j, expect.as_bytes());
            assert_eq!(
                j,
                od::io::data_get_json(&raw).as_bytes(),
                "the crate agrees"
            );

            // last_json mirrors the C single buffer
            let lj = CStr::from_ptr(obs_data_get_last_json(a))
                .to_bytes()
                .to_vec();
            assert_eq!(lj, j);

            // the pretty + defaults kinds route to the crate too
            let jp = CStr::from_ptr(obs_data_get_json_pretty(a))
                .to_bytes()
                .to_vec();
            assert_eq!(jp, od::io::data_get_json_pretty(&raw).as_bytes());
            let jd = CStr::from_ptr(obs_data_get_json_with_defaults(a))
                .to_bytes()
                .to_vec();
            assert_eq!(jd, od::io::data_get_json_defaults(&raw).as_bytes());

            // save_json writes the same bytes (no BOM, platform-neutral)
            let d = dir("json");
            let f = d.join("out.json");
            let fc = c(f.to_str().unwrap());
            assert!(obs_data_save_json(a, fc.as_ptr()));
            assert_eq!(std::fs::read(&f).unwrap(), j);

            obs_data_release(sub);
            obs_data_array_release(ar);
            obs_data_release(a);
        }
    }

    // The enum callback: the element handles are the elements' handles
    // (identity), no net reference change, NULL callback/array are no-ops
    // (the F-2 `Option<fn>` form: a C NULL is `None`).
    #[test]
    fn enum_callback_identity_and_no_net_refs() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: every handle is live for the call and released below.
        unsafe extern "C" fn collect(d: *mut c_void, param: *mut c_void) {
            // SAFETY: param is the caller's live Vec (the test's).
            unsafe { (*param.cast::<Vec<*mut c_void>>()).push(d) };
        }
        // SAFETY: the bridge's C-ABI entry points; every handle is created
        // by the calls below (none dangling) and released at the end.
        unsafe {
            let a = obs_data_create();
            let e1 = obs_data_create();
            let e2 = obs_data_create();
            let ar = obs_data_array_create();
            obs_data_array_push_back(ar, e1);
            obs_data_array_push_back(ar, e2);

            let before = data_ref(e1);
            let mut seen: Vec<*mut c_void> = vec![];
            obs_data_array_enum(
                ar,
                Some(collect),
                &mut seen as *mut Vec<*mut c_void> as *mut c_void,
            );
            assert_eq!(seen, vec![e1, e2], "in order, the elements' own handles");
            assert_eq!(data_ref(e1), before, "no net reference change");

            // the C `array && cb` guards
            obs_data_array_enum(ar, None, std::ptr::null_mut());
            obs_data_array_enum(std::ptr::null_mut(), Some(collect), std::ptr::null_mut());

            obs_data_release(e1);
            obs_data_release(e2);
            obs_data_array_release(ar);
            obs_data_release(a);
        }
    }

    // The vectorized NULL cases (01-scalars / 18-null-name-crash): reads
    // return the type's zero, writes/erases are no-ops, nothing crashes.
    #[test]
    fn null_and_missing_defense() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: NULL/stale arguments — the documented defensive cases
        // (the C reference would dereference them).
        unsafe {
            assert_eq!(obs_data_get_int(std::ptr::null_mut(), c("x").as_ptr()), 0);
            assert_eq!(
                CStr::from_ptr(obs_data_get_string(std::ptr::null_mut(), c("x").as_ptr()))
                    .to_bytes(),
                b""
            );
            assert!(!obs_data_get_bool(std::ptr::null_mut(), c("x").as_ptr()));
            assert_eq!(
                obs_data_get_double(std::ptr::null_mut(), c("x").as_ptr()),
                0.0
            );
            assert!(obs_data_get_obj(std::ptr::null_mut(), c("x").as_ptr()).is_null());
            assert!(!obs_data_has_user_value(
                std::ptr::null_mut(),
                c("x").as_ptr()
            ));
            assert!(obs_data_get_json(std::ptr::null_mut()).is_null());
            assert!(!obs_data_save_json(
                std::ptr::null_mut(),
                c("/tmp/x").as_ptr()
            ));
            obs_data_set_int(std::ptr::null_mut(), c("x").as_ptr(), 1);
            obs_data_erase(std::ptr::null_mut(), c("x").as_ptr());
            obs_data_clear(std::ptr::null_mut());
            // get_defaults(NULL) is the C's fresh empty object
            let fresh = obs_data_get_defaults(std::ptr::null_mut());
            assert!(!fresh.is_null());
            obs_data_release(fresh);

            // NULL name: the D2-conforming reads/writes
            let a = obs_data_create();
            obs_data_set_int(a, c("x").as_ptr(), 1);
            assert_eq!(obs_data_get_int(a, std::ptr::null()), 0);
            obs_data_set_int(a, std::ptr::null(), 5); // no-op
            assert_eq!(
                obs_data_get_int(a, c("x").as_ptr()),
                1,
                "the no-op changed nothing"
            );
            obs_data_erase(a, std::ptr::null()); // no-op
            assert!(obs_data_has_user_value(a, c("x").as_ptr()));
            assert!(obs_data_item_byname(a, std::ptr::null()).is_null());
            obs_data_release(a);
        }
    }

    // The item handle lifecycle through the C surface, incl. the D4
    // growth case (the C reference dangles the handle; the bridge's box
    // never moves).
    #[test]
    fn item_lifecycle_and_growth() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: every handle is live for the call and released below.
        unsafe {
            let a = obs_data_create();
            obs_data_set_int(a, c("p").as_ptr(), 1);
            obs_data_set_int(a, c("q").as_ptr(), 2);

            let mut ip = obs_data_first(a);
            assert!(!ip.is_null());
            assert_eq!(CStr::from_ptr(obs_data_item_get_name(ip)).to_bytes(), b"p");
            assert_eq!(obs_data_item_gettype(ip), 2, "OBS_DATA_NUMBER");
            assert_eq!(obs_data_item_numtype(ip), 1, "OBS_DATA_NUM_INT");
            assert_eq!(
                item_ref(ip),
                2,
                "the list reference + the handle (the C item ref is the same count)"
            );

            // the walk
            assert!(obs_data_item_next(&mut ip));
            assert_eq!(CStr::from_ptr(obs_data_item_get_name(ip)).to_bytes(), b"q");
            assert!(!obs_data_item_next(&mut ip));
            assert!(ip.is_null(), "*item is NULL at the end");

            // growth through the handle (D4): the handle stays valid, and
            // the grown item moves to the end of the list (the Q1 quirk)
            let mut ip2 = obs_data_item_byname(a, c("p").as_ptr());
            let long = c(&"x".repeat(64));
            obs_data_item_set_string(&mut ip2, long.as_ptr());
            assert!(!ip2.is_null());
            assert_eq!(CStr::from_ptr(obs_data_item_get_name(ip2)).to_bytes(), b"p");
            assert_eq!(obs_data_item_gettype(ip2), 1, "OBS_DATA_STRING");
            obs_data_item_release(&mut ip2);
            let mut it2 = obs_data_first(a);
            assert_eq!(CStr::from_ptr(obs_data_item_get_name(it2)).to_bytes(), b"q");
            assert!(obs_data_item_next(&mut it2));
            assert_eq!(CStr::from_ptr(obs_data_item_get_name(it2)).to_bytes(), b"p");
            assert!(!obs_data_item_next(&mut it2));

            // NULL slots: no-ops (the next_null/next_nullptr vectors)
            obs_data_item_release(std::ptr::null_mut());
            obs_data_item_remove(std::ptr::null_mut());
            let mut np: *mut c_void = std::ptr::null_mut();
            assert!(!obs_data_item_next(&mut np));

            // remove detaches the item from its object
            let mut hp = obs_data_item_byname(a, c("p").as_ptr());
            assert!(!hp.is_null());
            obs_data_item_remove(&mut hp);
            assert!(hp.is_null());
            assert!(obs_data_item_byname(a, c("p").as_ptr()).is_null());

            obs_data_release(a);
        }
    }

    #[test]
    fn fps_roundtrip_and_option() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: every handle is live for the call and released below.
        unsafe {
            let a = obs_data_create();
            let fps = MediaFramesPerSecond {
                numerator: 30,
                denominator: 1,
            };
            obs_data_set_frames_per_second(a, c("fps").as_ptr(), fps, std::ptr::null());
            let mut out = MediaFramesPerSecond {
                numerator: 7,
                denominator: 7,
            };
            assert!(obs_data_get_frames_per_second(
                a,
                c("fps").as_ptr(),
                &mut out,
                std::ptr::null_mut()
            ));
            assert_eq!((out.numerator, out.denominator), (30, 1));

            // the option member answers the option request
            obs_data_set_frames_per_second(a, c("auto").as_ptr(), fps, c("auto").as_ptr());
            let mut opt: *const c_char = std::ptr::null_mut();
            assert!(obs_data_get_frames_per_second(
                a,
                c("auto").as_ptr(),
                std::ptr::null_mut(),
                &mut opt
            ));
            assert_eq!(CStr::from_ptr(opt).to_bytes(), b"auto");

            // no option member: the out pointer stays untouched (Unset)
            let unset = c("<unset>");
            let mut opt2: *const c_char = unset.as_ptr();
            let mut out2 = MediaFramesPerSecond {
                numerator: 7,
                denominator: 7,
            };
            assert!(obs_data_get_frames_per_second(
                a,
                c("fps").as_ptr(),
                &mut out2,
                &mut opt2
            ));
            assert_eq!(CStr::from_ptr(opt2).to_bytes(), b"<unset>");

            // the default/autoselect name forms
            obs_data_set_default_frames_per_second(a, c("d").as_ptr(), fps, std::ptr::null());
            let mut od_ = MediaFramesPerSecond {
                numerator: 7,
                denominator: 7,
            };
            assert!(obs_data_get_default_frames_per_second(
                a,
                c("d").as_ptr(),
                &mut od_,
                std::ptr::null_mut()
            ));
            assert_eq!((od_.numerator, od_.denominator), (30, 1));

            obs_data_release(a);
        }
    }

    // ODD review round 1 (d) pinned at the bridge level: the C reference
    // writes the fps out ONLY when both members exist, so the caller's
    // preset survives the missing-member cases. `fps_roundtrip_and_option`
    // only exercises existing members — the seed-and-write-back in
    // `fps_get_c` (the old bridge zeroed the out) needs its own test.
    #[test]
    fn fps_missing_member_keeps_caller_preset() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: every handle is live for the call and released below.
        unsafe {
            let a = obs_data_create();
            // a value that is not an object at all, and an object whose
            // fps is missing its denominator member
            obs_data_set_int(a, c("plain").as_ptr(), 5);
            let partial = obs_data_create_from_json(c("{\"numerator\": 30}").as_ptr());
            assert!(!partial.is_null());
            obs_data_set_obj(a, c("partial").as_ptr(), partial);
            obs_data_release(partial);

            for name in [
                c("missing").as_ptr(),
                c("plain").as_ptr(),
                c("partial").as_ptr(),
            ] {
                // the caller's preset (C parity: the out is written only
                // when both members exist — never zeroed)
                let mut out = MediaFramesPerSecond {
                    numerator: 60,
                    denominator: 2,
                };
                assert!(
                    !obs_data_get_frames_per_second(a, name, &mut out, std::ptr::null_mut()),
                    "{} has no complete fps member",
                    CStr::from_ptr(name).to_str().unwrap()
                );
                assert_eq!(
                    (out.numerator, out.denominator),
                    (60, 2),
                    "the caller's fps preset must survive the missing-member case"
                );
            }

            // the same through the item handle (`fps_get_item_c`)
            let item = obs_data_item_byname(a, c("plain").as_ptr());
            assert!(!item.is_null());
            let mut out = MediaFramesPerSecond {
                numerator: 60,
                denominator: 2,
            };
            assert!(!obs_data_item_get_frames_per_second(
                item,
                &mut out,
                std::ptr::null_mut()
            ));
            assert_eq!((out.numerator, out.denominator), (60, 2));
            let mut rel = item;
            obs_data_item_release(&mut rel);

            obs_data_release(a);
        }
    }

    // ODD bug review round 1 (BUG 1) pinned at the bridge level: the C
    // `get_vec3` writes ONLY x/y/z on success and NOTHING on a missing
    // object — the caller's `w` lane survives the success path and the
    // whole out-param survives the missing path (the fps pattern). The old
    // bridge seeded a zeroed Vec3 and wrote it back, zeroing `w`.
    #[test]
    fn vec3_w_lane_parity() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: every handle is live for the call and released below.
        unsafe {
            let a = obs_data_create();
            let v = Vec3 {
                x: 1.0,
                y: 2.0,
                z: 3.0,
                w: 99.0,
            };
            let setters: [unsafe extern "C" fn(*mut c_void, *const c_char, *const Vec3); 3] = [
                obs_data_set_vec3,
                obs_data_set_default_vec3,
                obs_data_set_autoselect_vec3,
            ];
            let getters: [unsafe extern "C" fn(*mut c_void, *const c_char, *mut Vec3); 3] = [
                obs_data_get_vec3,
                obs_data_get_default_vec3,
                obs_data_get_autoselect_vec3,
            ];
            let missing = c("missing");
            for (i, name) in [c("v"), c("d"), c("s")].iter().enumerate() {
                // SAFETY: `a` is a live handle, `name` live string (the
                // outer unsafe block covers these calls).
                setters[i](a, name.as_ptr(), &v);
                // success: x/y/z written, the caller's `w` survives
                let mut out = Vec3 {
                    x: 9.0,
                    y: 8.0,
                    z: 7.0,
                    w: 6.0,
                };
                // SAFETY: every handle is live for the call.
                getters[i](a, name.as_ptr(), &mut out);
                assert_eq!((out.x, out.y, out.z), (1.0, 2.0, 3.0));
                assert_eq!(out.w, 6.0, "the caller's w lane must survive");
                // missing member: the ENTIRE out-param is untouched (C parity)
                let mut out2 = Vec3 {
                    x: 9.0,
                    y: 8.0,
                    z: 7.0,
                    w: 6.0,
                };
                // SAFETY: every handle is live for the call.
                getters[i](a, missing.as_ptr(), &mut out2);
                assert_eq!(
                    (out2.x, out2.y, out2.z, out2.w),
                    (9.0, 8.0, 7.0, 6.0),
                    "the caller's preset must survive the missing-member case"
                );
            }
            obs_data_release(a);
        }
    }

    // ODD bug review round 1 (BUG 2) pinned at the bridge level: names are
    // byte strings (S-014 §4.1/§9 — invalid UTF-8 included). The old bridge
    // stored names byte-exactly (the `_bytes` setters) but looked them up
    // lossily, so an item stored under invalid UTF-8 was unreachable,
    // unerasable and reported the wrong type-presence. Every name-taking
    // export routes the raw bytes now (the crate's `_bytes` API).
    #[test]
    fn non_utf8_name_roundtrip() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: every handle is live for the call and released below.
        unsafe {
            let a = obs_data_create();
            let bad = CString::new(vec![b'k', 0xff]).unwrap(); // "k\xff"
            obs_data_set_int(a, bad.as_ptr(), 7);
            // the byte-exact name resolves for every lookup family
            assert_eq!(obs_data_get_int(a, bad.as_ptr()), 7);
            assert!(obs_data_has_user_value(a, bad.as_ptr()));
            let it = obs_data_item_byname(a, bad.as_ptr());
            assert!(!it.is_null(), "item_byname must find the byte-exact name");
            let mut rel = it;
            obs_data_item_release(&mut rel);
            // erase is no longer a silent no-op
            obs_data_erase(a, bad.as_ptr());
            assert!(!obs_data_has_user_value(a, bad.as_ptr()));
            assert_eq!(obs_data_get_int(a, bad.as_ptr()), 0);
            obs_data_release(a);
        }
    }

    // The C R21 capture (the `va_list` handler cannot be defined in Rust —
    // the same helper file the abi_config tests use).
    unsafe extern "C" {
        fn log_test_cap_store(lvl: c_int, fmt: *const c_char, args: *mut c_void, p: *mut c_void);
        fn log_test_cap_last(lvl: *mut c_int) -> *const c_char;
    }

    /// The last captured formatted message + level.
    fn last_log() -> (c_int, String) {
        let mut lvl: c_int = -1;
        // SAFETY: `lvl` is live for the call; the returned pointer is valid until the next log call.
        let ptr = unsafe { log_test_cap_last(&mut lvl) };
        if ptr.is_null() {
            return (lvl, String::new());
        }
        // SAFETY: a live NUL-terminated capture slot.
        let s = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned();
        (lvl, s)
    }

    /// R70: the parse failure logs the C line with jansson's error line +
    /// text — `modservice/13-module-metadata` and `obsdata/16-json-read-errors`
    /// pin these exact messages (`json::tests::parse_error_line_and_text`
    /// pins the crate side for 111 inputs).
    #[test]
    fn json_parse_error_logs_jansson_line_and_text() {
        // The capture window is fenced against the whole module (P1-06 CI
        // fix): the sibling tests serialize on the module-local TEST_LOCK
        // (the registry walk) and several of them log — e.g. the
        // `{invalid` parse in `json_parse_and_file_roundtrip` — so holding
        // TEST_LOCK here keeps their blog lines out of this test's capture
        // buffer. Unfenced, the sibling's "near 'invalid'" line raced this
        // test's `last_log()` (the rustc-1.100.1 coverage-job failure;
        // thread-timing dependent — the 1.99.1 runs missed it) and the
        // panic poisoned both locks for the successors. Order: the
        // crate-wide lock first (this is the only test taking both, so no
        // lock cycle exists).
        let _lock = crate::LOG_HANDLER_LOCK.lock().unwrap();
        let _sibling = TEST_LOCK.lock().unwrap();
        // SAFETY: the C log-handler setter; `log_test_cap_store` is a valid C function pointer for the process lifetime (test).
        unsafe {
            base_set_log_handler(Some(log_test_cap_store as LogHandler), std::ptr::null_mut())
        };
        const PREFIX: &str = "obs-data.c: [obs_data_create_from_json] Failed reading json string ";
        for (json, want) in [
            // the `13-module-metadata` "Broken" module vector
            (
                "{ this is not json",
                "(1): string or '}' expected near 'this'",
            ),
            ("5", "(1): '[' or '{' expected near '5'"),
            (
                r#"{"a":1,"a":2}"#,
                r#"(1): duplicate object key near '"a"'"#,
            ),
            ("{", "(1): string or '}' expected near end of file"),
        ] {
            // SAFETY: `json` is a live NUL-terminated C string for the call.
            let d = unsafe { obs_data_create_from_json(c(json).as_ptr()) };
            assert!(d.is_null(), "{json:?} must not parse");
            let (lvl, msg) = last_log();
            assert_eq!(lvl, LOG_ERROR);
            assert_eq!(msg, format!("{PREFIX}{want}"), "input {json:?}");
        }
        // C: json_loads(NULL) fails with line -1 / "wrong arguments"
        // SAFETY: NULL argument — the documented defensive case.
        assert!(unsafe { obs_data_create_from_json(std::ptr::null_mut()) }.is_null());
        let (lvl, msg) = last_log();
        assert_eq!(lvl, LOG_ERROR);
        assert_eq!(msg, format!("{PREFIX}(-1): wrong arguments"));

        // `create_from_json_file` goes through the same log (the C's
        // `create_from_json_file` calls `create_from_json`)
        let dir = dir("json-log");
        let f = dir.join("broken.json");
        std::fs::write(&f, b"{ this is not json").unwrap();
        let fc = c(f.to_str().unwrap());
        // SAFETY: `fc` is a live NUL-terminated C path for the call.
        assert!(unsafe { obs_data_create_from_json_file(fc.as_ptr()) }.is_null());
        let (lvl, msg) = last_log();
        assert_eq!(lvl, LOG_ERROR);
        assert_eq!(
            msg,
            PREFIX.to_owned() + "(1): string or '}' expected near 'this'"
        );
    }

    #[test]
    fn json_parse_and_file_roundtrip() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: every handle is live for the call and released below.
        unsafe {
            let d = obs_data_create_from_json(c("{\"a\":1}").as_ptr());
            assert!(!d.is_null());
            assert_eq!(obs_data_get_int(d, c("a").as_ptr()), 1);
            // the parse failure returns NULL and logs the C line with
            // jansson's line + text (the next test)
            assert!(obs_data_create_from_json(c("{invalid").as_ptr()).is_null());
            obs_data_release(d);

            let dir = dir("files");
            let f = dir.join("x.json");
            let fc = c(f.to_str().unwrap());
            let a = obs_data_create();
            obs_data_set_int(a, c("k").as_ptr(), 7);
            assert!(obs_data_save_json(a, fc.as_ptr()));
            let l = obs_data_create_from_json_file(fc.as_ptr());
            assert!(!l.is_null());
            assert_eq!(obs_data_get_int(l, c("k").as_ptr()), 7);
            // the safe loader: the missing file + an empty backup ext -> NULL
            let missing = dir.join("missing.json");
            assert!(
                obs_data_create_from_json_file_safe(
                    c(missing.to_str().unwrap()).as_ptr(),
                    c("").as_ptr()
                )
                .is_null()
            );
            // save_json_safe: temp write + rename
            let tmp = c("tmp");
            assert!(obs_data_save_json_safe(
                a,
                fc.as_ptr(),
                tmp.as_ptr(),
                std::ptr::null()
            ));
            assert!(f.exists());
            obs_data_release(l);
            obs_data_release(a);
        }
    }
}
