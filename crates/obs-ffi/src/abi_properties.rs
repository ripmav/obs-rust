//! P1-27.6 (WP-43): the C ABI for `obs-properties.c` (S-015) — the full
//! `obs_properties_t` / `obs_property_t` surface (the 109 EXPORT symbols of
//! `libobs/obs-properties.h`).
//!
//! The C handles are opaque (`typedef struct obs_properties obs_properties_t`)
//! in both builds, so the bridge is the only place that knows what lives
//! behind them. The layout is:
//!
//! - every container is one `Box<CContainer>` holding an
//!   [`obs_properties::ObsProperties`] — the C `obs_properties_t *` is the
//!   box address;
//! - every property is one `Box<CProp>` holding an
//!   [`obs_properties::ObsProperty`] plus the C callbacks registered for it
//!   and the C-owned copies of its strings — the C `obs_property_t *` is the
//!   box address.
//!
//! Pointer identity (S-015 §3.3, the C pointer-stability contract the
//! conformance harness checks by pointer comparison): the boxes are never
//! moved, so `obs_properties_get_parent` / `obs_property_group_content`
//! return exactly the address the container was created with, and two
//! `obs_properties_get` results for the same property are equal. The crate
//! handle's `Rc` allocation address (`as_ptr`, S-015 §3.3) is the registry
//! key that maps a C pointer back to its box.
//!
//! Ownership mirrors the C reference: the boxes are the strong references
//! the C code's handles represent. `obs_properties_destroy` frees the whole
//! tree (every `CProp` in the tree, then every group-content `CContainer`,
//! then the root — so the crate's `Rc` cascade runs the C destroy order:
//! the container's param callback first, then the properties in insertion
//! order, a group's content destroyed with its group property).
//! `obs_properties_remove_by_name` frees the removed property the same way
//! (a removed group destroys its content subtree, S-015 R06/R12).
//!
//! Strings: the C getters return pointers valid until that same attribute
//! is changed, removed, or the property is destroyed (S-015 §3.3): each
//! attribute keeps its own C-owned (`bstrdup`) allocation — a scalar
//! setter frees and re-stores its own field, a list/option add stores
//! only the new pair, an insert moves the stored tuples (the allocations
//! stay), a remove frees exactly the removed pair, a clear frees all. The
//! safe crate returns owned copies, so the `CProp` owns the allocations.
//!
//! The two S-015 warnings the crate documents but cannot emit (it has no
//! logger — `model.rs` R09/R27) are wired here, the FFI layer: the R09
//! duplicate-name `"Property '<name>' exists"` (logged from every `add_*`'
//! pre-check, at the level where the name is found, exactly like C's
//! `contains_prop`) and the R27 editable-list refusal
//! `"List '<name>', error: Editable combo boxes must be of the 'string'
//! type"` (after the R09 check, C order).
//!
//! Callbacks: the C function pointers (`obs_property_modified_t`,
//! `obs_property_modified2_t`, `obs_property_clicked_t`) are stored in the
//! `CProp`; the crate stores fixed trampolines that resolve the property
//! back to its `CProp` by identity and forward to the stored C function
//! with the canonical C pointers (the top-most container / this container
//! choice, the v1-beats-v2 rule and the shared priv slot are all crate
//! logic, S-015 Q-4/Q-5).

use std::collections::HashMap;
use std::os::raw::{c_char, c_int, c_void};
use std::sync::Mutex;

use obs_properties::{
    ButtonType, ComboFormat, ComboType, GroupType, MediaFps, ObsProperties, ObsProperty, PathType,
    PropType, SettingsHandle, TextInfoType, TextType, frame_rate_clear, frame_rate_fps_range_max,
    frame_rate_fps_range_min, frame_rate_fps_ranges_clear, frame_rate_fps_ranges_count,
    frame_rate_options_clear, frame_rate_options_count, group_content, group_type,
    properties_add_bool, properties_add_button2, properties_add_color, properties_add_color_alpha,
    properties_add_editable_list, properties_add_float, properties_add_float_slider,
    properties_add_font, properties_add_frame_rate, properties_add_group, properties_add_int,
    properties_add_int_slider, properties_add_list, properties_add_path, properties_add_text,
    properties_apply_settings, properties_create, properties_create_param, properties_first,
    properties_get, properties_get_flags, properties_get_param, properties_get_parent,
    properties_remove_by_name, properties_set_flags, properties_set_param, property_button_clicked,
    property_button_set_type, property_button_set_url, property_button_type, property_button_url,
    property_description, property_editable_list_default_path, property_editable_list_filter,
    property_editable_list_type, property_enabled, property_float_max, property_float_min,
    property_float_set_limits, property_float_set_suffix, property_float_step,
    property_float_suffix, property_float_type, property_get_type, property_int_max,
    property_int_min, property_int_set_limits, property_int_set_suffix, property_int_step,
    property_int_suffix, property_int_type, property_list_add_bool, property_list_add_float,
    property_list_add_int, property_list_add_string, property_list_clear, property_list_format,
    property_list_insert_bool, property_list_insert_float, property_list_insert_int,
    property_list_insert_string, property_list_item_bool, property_list_item_count,
    property_list_item_disable, property_list_item_disabled, property_list_item_float,
    property_list_item_int, property_list_item_remove, property_list_type,
    property_long_description, property_modified, property_name, property_next,
    property_path_default_path, property_path_filter, property_path_type, property_set_description,
    property_set_enabled, property_set_long_description, property_set_modified_callback,
    property_set_modified_callback2, property_set_visible, property_text_info_type,
    property_text_info_word_wrap, property_text_monospace, property_text_set_info_type,
    property_text_set_info_word_wrap, property_text_set_monospace, property_text_type,
    property_visible,
};
use obs_properties::{
    property_frame_rate_fps_range_add as prop_fps_range_add,
    property_frame_rate_fps_range_insert as prop_fps_range_insert,
    property_frame_rate_option_add as prop_option_add,
    property_frame_rate_option_insert as prop_option_insert,
};

use crate::abi_common::{bfree, bstrdup_bytes, c_bytes};

/// C `void (*)(void *param)` — the container param destroy callback.
///
/// `Option` (the house `ConfirmCallback` pattern): a C NULL function pointer
/// is a valid value only as `None` — this toolchain treats a bare fn-pointer
/// type as non-null (a NULL passed across the C ABI is then miscompiled away
/// in null checks; rustc 1.99.1, P1-27.6 finding F-2). cbindgen renders the
/// alias as a plain C function-pointer typedef.
pub type PropertyDestroyFn = Option<unsafe extern "C" fn(*mut c_void)>;
/// C `obs_property_modified_t` — `(props, property, settings)` (see
/// [`PropertyDestroyFn`]).
pub type PropertyModifiedFn =
    Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> bool>;
/// C `obs_property_modified2_t` — `(priv, props, property, settings)` (see
/// [`PropertyDestroyFn`]).
pub type PropertyModified2Fn =
    Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> bool>;
/// C `obs_property_clicked_t` — `(props, property, data)` (see
/// [`PropertyDestroyFn`]).
pub type PropertyClickedFn =
    Option<unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> bool>;

/// C `struct media_frames_per_second` (media-io/frame-rate.h): the `#[repr(C)]`
/// mirror (same two `uint32_t` fields as the crate's `MediaFps`; cbindgen
/// renders the local name, the C headers say `struct media_frames_per_second`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MediaFramesPerSecond {
    pub numerator: u32,
    pub denominator: u32,
}

/// The first three fields of C `struct obs_context_data` (obs-internal.h);
/// `data` (the object's private-data pointer that `obs_property_button_clicked`
/// passes to a button callback without a priv) is at byte 16. Only `data` is
/// read — a live context is far larger than this prefix.
#[repr(C)]
struct ContextData {
    _name: *mut c_char,
    _uuid: *const c_char,
    data: *mut c_void,
}

/// The C `obs_properties_t` allocation: the bridge's strong reference to the
/// container (the handle C thinks it owns) — freed by
/// `obs_properties_destroy` (or when the container is a group content and
/// its group property is destroyed).
struct CContainer {
    handle: ObsProperties,
}

/// The C `obs_property_t` allocation: the strong reference to the property,
/// the registered C callbacks (keyed here so the crate's fixed trampolines
/// can resolve them by property identity) and the C-owned copies of the
/// property's strings (the `const char *` stability of the C getters).
struct CProp {
    handle: ObsProperty,
    modified: PropertyModifiedFn,
    modified2: PropertyModified2Fn,
    clicked: PropertyClickedFn,
    name: *mut c_char,
    desc: *mut c_char,
    long_desc: *mut c_char,
    suffix: *mut c_char,
    filter: *mut c_char,
    default_path: *mut c_char,
    url: *mut c_char,
    /// `(name, string value)` per list item — `name` for every format,
    /// `string value` (NULL for non-STRING lists) for the STRING format.
    items: Vec<(*mut c_char, *mut c_char)>,
    /// `(name, description)` per frame-rate option.
    options: Vec<(*mut c_char, *mut c_char)>,
}

impl Drop for CProp {
    fn drop(&mut self) {
        // SAFETY: every field is NULL or a live C allocation from `bstrdup_bytes` (S-001 allocator), freed exactly once here.
        unsafe {
            bfree(self.name);
            bfree(self.desc);
            bfree(self.long_desc);
            bfree(self.suffix);
            bfree(self.filter);
            bfree(self.default_path);
            bfree(self.url);
        }
        for (n, v) in self.items.drain(..) {
            // SAFETY: stored C allocations (or NULL).
            unsafe {
                bfree(n);
                bfree(v);
            }
        }
        for (n, v) in self.options.drain(..) {
            // SAFETY: stored C allocations (or NULL).
            unsafe {
                bfree(n);
                bfree(v);
            }
        }
    }
}

/// C pointer → the container box. Keyed by the crate handle's `Rc`
/// allocation address (S-015 §3.3 identity). Entries are removed only by
/// the bridge's own destroy/remove calls, so a live C pointer always
/// resolves (and a freed pointer never does). `Option` because
/// `HashMap::new` is not const (lazy first use); the value is the box
/// address (a raw pointer — unconditionally `Send`, and each thread only
/// ever dereferences boxes it created itself, single-threaded C flow).
/// A C box pointer stored in the global registries.
///
/// # Safety
/// Raw pointers are not auto-`Send` in this toolchain; the pointers here
/// are only ever dereferenced by the thread that created them (the C flow
/// is single-threaded — the registries exist to resolve a pointer during a
/// live call, never to share it across threads).
#[derive(Clone, Copy)]
struct BoxPtr(*mut c_void);
// SAFETY: the box is never shared across threads — every C call resolves it on the calling thread (the C flow is single-threaded; the registries exist to resolve a pointer during a live call).
unsafe impl Send for BoxPtr {}

static CONT_MAP: Mutex<Option<HashMap<usize, BoxPtr>>> = Mutex::new(None);
/// C pointer → the property box (same keying).
static PROP_MAP: Mutex<Option<HashMap<usize, BoxPtr>>> = Mutex::new(None);

fn with_cont_map<R>(f: impl FnOnce(&mut HashMap<usize, BoxPtr>) -> R) -> R {
    let mut m = CONT_MAP.lock().unwrap();
    let map = m.get_or_insert_with(HashMap::new);
    f(map)
}

fn with_prop_map<R>(f: impl FnOnce(&mut HashMap<usize, BoxPtr>) -> R) -> R {
    let mut m = PROP_MAP.lock().unwrap();
    let map = m.get_or_insert_with(HashMap::new);
    f(map)
}

/// # Safety
/// `ptr` must be a non-dangling pointer stored in the map by this module
/// (the entry outlives every C call that can reach it — see the map docs).
fn cont_of(ptr: *mut c_void) -> Option<&'static CContainer> {
    let p = with_cont_map(|m| m.get(&(ptr as usize)).copied().map(|p| p.0))?;
    // SAFETY: `p` is a box address stored in this module's map (the entry outlives every C call that can reach it — see the map docs).
    Some(unsafe { &*(p as *const CContainer) })
}

/// # Safety
/// As [`cont_of`].
fn prop_of(ptr: *mut c_void) -> Option<&'static CProp> {
    let p = with_prop_map(|m| m.get(&(ptr as usize)).copied().map(|p| p.0))?;
    // SAFETY: `p` is a box address stored in this module's map (the entry outlives every C call that can reach it — see the map docs).
    Some(unsafe { &*(p as *const CProp) })
}

/// # Safety
/// As [`cont_of`].
fn prop_of_mut(ptr: *mut c_void) -> Option<&'static mut CProp> {
    let p = with_prop_map(|m| m.get_mut(&(ptr as usize)).copied().map(|p| p.0))?;
    // SAFETY: `p` is a box address stored in this module's map (the entry outlives every C call that can reach it — see the map docs).
    Some(unsafe { &mut *(p as *mut CProp) })
}

/// A NULL-safe C `const char *` as a lossy owned `String` (the crate
/// stores `String`s; non-UTF-8 bytes are U+FFFD-replaced — the conformance
/// vectors are ASCII).
fn cstr(p: *const c_char) -> Option<String> {
    c_bytes(p).map(|b| String::from_utf8_lossy(b).into_owned())
}

/// C `bstrdup` of a (possibly `None`) Rust string (NULL for `None`).
///
/// # Safety
/// The result is C-owned (S-001 allocator) and must be freed with `bfree`.
unsafe fn store(s: Option<&str>) -> *mut c_char {
    match s {
        // SAFETY: `bstrdup_bytes` — a C-owned copy (S-001 allocator), freed exactly once by the owning `CProp`.
        Some(s) => unsafe { bstrdup_bytes(s.as_bytes()) },
        None => std::ptr::null_mut(),
    }
}

/// One S-015 R09/R27 warning through the C log handler (the `blog(level,
/// "%s", msg)` form every other bridge uses).
fn log_warning(msg: &str) {
    crate::blog(crate::LOG_WARNING, msg);
}

/// The top-most container (S-015 §6.1): follow `obs_properties_get_parent`
/// until there is none. C's `has_prop` always checks against this.
fn topmost(c: &ObsProperties) -> ObsProperties {
    let mut cur = c.clone();
    while let Some(p) = properties_get_parent(&cur) {
        cur = p;
    }
    cur
}

/// C `has_prop(props, name)` — the name exists anywhere in the top-most
/// tree (direct or nested; `obs_properties_get` is C `contains_prop`'s
/// search).
fn is_dup(c: &ObsProperties, name: &str) -> bool {
    properties_get(&topmost(c), name).is_some()
}

/// True if `target` is the content of some group in `c`'s tree
/// (C `check_property_group_recursion`, minus the impossible
/// "group contains itself" arm).
fn tree_contains(c: &ObsProperties, target: &ObsProperties) -> bool {
    let mut p = properties_first(c);
    while p.is_some() {
        let q = p.clone().unwrap();
        if property_get_type(&q) == PropType::GROUP {
            let Some(g) = group_content(&q) else {
                if !property_next(&mut p) {
                    break;
                }
                continue;
            };
            if g.as_ptr() == target.as_ptr() || tree_contains(&g, target) {
                return true;
            }
        }
        if !property_next(&mut p) {
            break;
        }
    }
    false
}

/// C `obs_properties_remove_by_name`'s search: a direct child of `c` first,
/// then each group's content in order, recursively. Returns the property
/// (and, for a group, its content container) that the crate's
/// `properties_remove_by_name` will remove.
fn find_removable(c: &ObsProperties, name: &str) -> Option<(ObsProperty, Option<ObsProperties>)> {
    let mut p = properties_first(c);
    while p.is_some() {
        let q = p.clone().unwrap();
        if property_name(&q) == name {
            let content = if property_get_type(&q) == PropType::GROUP {
                group_content(&q)
            } else {
                None
            };
            return Some((q, content));
        }
        if !property_next(&mut p) {
            break;
        }
    }
    for q in direct_groups(c) {
        if let Some(found) = find_removable(&q, name) {
            return Some(found);
        }
    }
    None
}

/// The direct group contents of `c`, in insertion order.
fn direct_groups(c: &ObsProperties) -> Vec<ObsProperties> {
    let mut out = vec![];
    let mut p = properties_first(c);
    while p.is_some() {
        let q = p.clone().unwrap();
        if property_get_type(&q) == PropType::GROUP {
            let Some(g) = group_content(&q) else {
                if !property_next(&mut p) {
                    break;
                }
                continue;
            };
            out.push(g);
        }
        if !property_next(&mut p) {
            break;
        }
    }
    out
}

/// Free the `CProp` of every property in `c`'s tree and the
/// `CContainer` of every group content in `c`'s tree (`c` itself
/// included — `free_tree_contents` is called with the root for
/// `obs_properties_destroy`, with the removed content for
/// `remove_by_name`). After this, the crate's tree links are the only
/// strong references left, so the subsequent drop of the root/content
/// handle runs the C destroy cascade.
fn free_tree_contents(c: &ObsProperties) {
    let mut prop_ids = vec![];
    let mut cont_ids = vec![];
    collect_tree(c, &mut prop_ids, &mut cont_ids);
    free_prop_ids(&prop_ids);
    free_cont_ids(&cont_ids);
}

fn collect_tree(c: &ObsProperties, prop_ids: &mut Vec<usize>, cont_ids: &mut Vec<usize>) {
    let mut p = properties_first(c);
    while p.is_some() {
        let q = p.clone().unwrap();
        prop_ids.push(q.as_ptr());
        if property_get_type(&q) == PropType::GROUP {
            let Some(g) = group_content(&q) else {
                if !property_next(&mut p) {
                    break;
                }
                continue;
            };
            cont_ids.push(g.as_ptr());
            collect_tree(&g, prop_ids, cont_ids);
        }
        if !property_next(&mut p) {
            break;
        }
    }
}

fn free_prop_ids(ids: &[usize]) {
    let ptrs: Vec<*mut c_void> = with_prop_map(|m| {
        ids.iter()
            .filter_map(|id| m.remove(id).map(|p| p.0))
            .collect()
    });
    for p in ptrs {
        // SAFETY: the map is the sole owner of each box (removed above); dropping runs the `CProp` drop (string frees + handle drop).
        unsafe { drop(Box::from_raw(p as *mut CProp)) };
    }
}

fn free_cont_ids(ids: &[usize]) {
    let ptrs: Vec<*mut c_void> = with_cont_map(|m| {
        ids.iter()
            .filter_map(|id| m.remove(id).map(|p| p.0))
            .collect()
    });
    for p in ptrs {
        // SAFETY: the map is the sole owner of each box (removed above).
        unsafe { drop(Box::from_raw(p as *mut CContainer)) };
    }
}

/// Register a new property box and return its C pointer.
///
/// # Safety
/// `h` must be a freshly added property (its `Rc` identity not yet in the
/// map); the caller keeps the container alive for the property's lifetime
/// (the crate's owner link does).
unsafe fn register_prop(h: &ObsProperty, f: impl FnOnce(&mut CProp)) -> *mut c_void {
    let ptr = Box::into_raw(Box::new(CProp::init(h)));
    // SAFETY: `ptr` is a fresh box (no alias).
    f(unsafe { &mut *ptr });
    with_prop_map(|m| m.insert(h.as_ptr(), BoxPtr(ptr as *mut c_void)));
    // The C handle value is the crate `Rc` identity (S-015 §3.3) — the
    // registry key; the box itself is never exposed to C.
    h.as_ptr() as *mut c_void
}

impl CProp {
    /// Build the C string store from the crate's getters (called once,
    /// right after the add).
    fn init(h: &ObsProperty) -> Self {
        let ty = property_get_type(h);
        let (filter, default_path) = match ty {
            PropType::PATH => (property_path_filter(h), property_path_default_path(h)),
            PropType::EDITABLE_LIST => (
                property_editable_list_filter(h),
                property_editable_list_default_path(h),
            ),
            _ => (None, None),
        };
        let suffix = match ty {
            PropType::INT => property_int_suffix(h),
            PropType::FLOAT => property_float_suffix(h),
            _ => None,
        };
        let url = if ty == PropType::BUTTON {
            property_button_url(h)
        } else {
            None
        };
        let cp = CProp {
            handle: h.clone(),
            modified: None,
            modified2: None,
            clicked: None,
            // SAFETY: `store` — C-owned (or NULL), freed in the `Drop` impl.
            name: unsafe { store(Some(&property_name(h))) },
            // SAFETY: `store`.
            desc: unsafe { store(property_description(h).as_deref()) },
            // SAFETY: `store`.
            long_desc: unsafe { store(property_long_description(h).as_deref()) },
            // SAFETY: `store`.
            suffix: unsafe { store(suffix.as_deref()) },
            // SAFETY: `store`.
            filter: unsafe { store(filter.as_deref()) },
            // SAFETY: `store`.
            default_path: unsafe { store(default_path.as_deref()) },
            // SAFETY: `store` (a button's URL, or NULL).
            url: unsafe { store(url.as_deref()) },
            items: vec![],
            options: vec![],
        };
        // A fresh list/frame-rate property starts with no items/options
        // (the crate's add functions), so there are no string copies to
        // store yet — each mutation stores/frees its own pair (S-015
        // §3.3).
        cp
    }
}

/// Store the C-owned copies of one new list item's strings and append the
/// pair (mirror of C's `add_item`: only the new item is `bstrdup`ed — the
/// existing items' allocations stay untouched, S-015 §3.3). `val` is
/// `None` for the non-STRING formats (C's `item.str` is NULL then).
fn push_item(cp: &mut CProp, name: Option<&str>, val: Option<&str>) {
    // SAFETY: `store`.
    let n = unsafe { store(name) };
    // SAFETY: `store` (NULL for the non-STRING formats, like C's `item.str`).
    let v = unsafe { store(val) };
    cp.items.push((n, v));
}

/// As [`push_item`], but insert the pair at `idx` (mirror of C's
/// `insert_item`: `da_insert` moves the stored tuples, the allocations
/// stay).
fn insert_item(cp: &mut CProp, idx: usize, name: Option<&str>, val: Option<&str>) {
    // SAFETY: `store`.
    let n = unsafe { store(name) };
    // SAFETY: `store` (NULL for the non-STRING formats, like C's `item.str`).
    let v = unsafe { store(val) };
    cp.items.insert(idx, (n, v));
}

/// Free exactly the removed item's pair (mirror of C's `list_item_free` on
/// the erased element only; out of range is a no-op, like the crate).
fn remove_item(cp: &mut CProp, idx: usize) {
    if idx < cp.items.len() {
        let (n, v) = cp.items.remove(idx);
        // SAFETY: stored C allocations (or NULL).
        unsafe {
            bfree(n);
            bfree(v);
        }
    }
}

/// Free every stored item pair (mirror of C's `list_data_free` on
/// `obs_property_list_clear`).
fn clear_items(cp: &mut CProp) {
    for (n, v) in cp.items.drain(..) {
        // SAFETY: stored C allocations (or NULL).
        unsafe {
            bfree(n);
            bfree(v);
        }
    }
}

/// Store the C-owned copies of one new frame-rate option's strings and
/// append the pair (mirror of C's `da_push_back_new`: only the new option
/// is `bstrdup`ed — the existing options' allocations stay untouched,
/// S-015 §3.3).
fn push_option(cp: &mut CProp, name: Option<&str>, desc: Option<&str>) {
    // SAFETY: `store`.
    let n = unsafe { store(name) };
    // SAFETY: `store`.
    let d = unsafe { store(desc) };
    cp.options.push((n, d));
}

/// As [`push_option`], but insert the pair at `idx` (mirror of C's
/// `da_insert_new`: the stored tuples move, the allocations stay).
fn insert_option(cp: &mut CProp, idx: usize, name: Option<&str>, desc: Option<&str>) {
    // SAFETY: `store`.
    let n = unsafe { store(name) };
    // SAFETY: `store`.
    let d = unsafe { store(desc) };
    cp.options.insert(idx, (n, d));
}

/// Free every stored option pair (mirror of C's
/// `frame_rate_data_options_free` on the clears).
fn clear_options(cp: &mut CProp) {
    for (n, v) in cp.options.drain(..) {
        // SAFETY: stored C allocations (or NULL).
        unsafe {
            bfree(n);
            bfree(v);
        }
    }
}

// ---------------------------------------------------------------------------
// Callback trampolines (the crate stores these fixed `fn` pointers; the C
// function itself is resolved from the `CProp` by property identity).
// ---------------------------------------------------------------------------

/// `obs_property_modified_t` forwarder: look up the stored C callback and
/// call it with the canonical C pointers (the properties argument is
/// whatever container the crate handed over — the top-most one for
/// `obs_property_modified`, the applied container for
/// `obs_properties_apply_settings`).
fn modified_trampoline(props: &ObsProperties, p: &ObsProperty, s: &SettingsHandle) -> bool {
    let Some(cp) = prop_of(p.as_ptr() as *mut c_void) else {
        return false; // unreachable: a live property is always registered
    };
    let Some(f) = cp.modified else {
        return false; // unreachable: the crate only calls when set
    };
    // SAFETY: `f` is the caller's live C callback; the identity pointers are canonical handle values for the call; `s` is an opaque pass-through (never dereferenced here).
    unsafe {
        f(
            props.as_ptr() as *mut c_void,
            p.as_ptr() as *mut c_void,
            s.as_ptr(),
        )
    }
}

/// `obs_property_modified2_t` forwarder (the priv is the crate's shared
/// slot value, S-015 Q-4).
fn modified2_trampoline(
    priv_: *mut c_void,
    props: &ObsProperties,
    p: &ObsProperty,
    s: &SettingsHandle,
) -> bool {
    let Some(cp) = prop_of(p.as_ptr() as *mut c_void) else {
        return false;
    };
    let Some(f) = cp.modified2 else {
        return false;
    };
    // SAFETY: as `modified_trampoline`.
    unsafe {
        f(
            priv_,
            props.as_ptr() as *mut c_void,
            p.as_ptr() as *mut c_void,
            s.as_ptr(),
        )
    }
}

/// `obs_property_clicked_t` forwarder (`data` is the property priv or the
/// object's private data — the crate chose, S-015 Q-4).
fn clicked_trampoline(props: &ObsProperties, p: &ObsProperty, data: *mut c_void) -> bool {
    let Some(cp) = prop_of(p.as_ptr() as *mut c_void) else {
        return false;
    };
    let Some(f) = cp.clicked else {
        return false;
    };
    // SAFETY: as `modified_trampoline`.
    unsafe {
        f(
            props.as_ptr() as *mut c_void,
            p.as_ptr() as *mut c_void,
            data,
        )
    }
}

/// The C `void (*)(void *)` param destroy callback as the crate's
/// `DestroyCb`.
///
/// # Safety
/// `extern "C" fn` and the Rust ABI agree for this signature (one pointer
/// argument, no return) on every supported target — the same transmute
/// the log-sink install uses (the house `CLogFn` pattern).
fn to_destroy_cb(f: PropertyDestroyFn) -> Option<obs_properties::DestroyCb> {
    f.map(|f| {
        // SAFETY: `extern "C" fn` and the Rust ABI agree for this signature (one pointer argument, no return) on every supported target — the same transmute the log-sink install uses (the house `CLogFn` pattern).
        unsafe {
            std::mem::transmute::<unsafe extern "C" fn(*mut c_void), obs_properties::DestroyCb>(f)
        }
    })
}

// ---------------------------------------------------------------------------
// Container lifecycle and iteration
// ---------------------------------------------------------------------------

/// `EXPORT obs_properties_t *obs_properties_create(void)`
///
/// # Safety
/// None — returns a fresh bridge-owned container (valid until
/// `obs_properties_destroy`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_create() -> *mut c_void {
    let h = properties_create();
    let id = h.as_ptr();
    let ptr = Box::into_raw(Box::new(CContainer { handle: h }));
    with_cont_map(|m| m.insert(id, BoxPtr(ptr as *mut c_void)));
    id as *mut c_void
}

/// `EXPORT obs_properties_t *obs_properties_create_param(void *param,
/// void (*destroy)(void *param))`
///
/// # Safety
/// `destroy`, when non-NULL, is a live C function for the param's lifetime
/// (run by `obs_properties_destroy` / `obs_properties_set_param`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_create_param(
    param: *mut c_void,
    destroy: PropertyDestroyFn,
) -> *mut c_void {
    let h = properties_create_param(param, to_destroy_cb(destroy));
    let id = h.as_ptr();
    let ptr = Box::into_raw(Box::new(CContainer { handle: h }));
    with_cont_map(|m| m.insert(id, BoxPtr(ptr as *mut c_void)));
    id as *mut c_void
}

/// `EXPORT void obs_properties_destroy(obs_properties_t *props)`
///
/// # Safety
/// `props` must be NULL or a live container from this bridge's
/// `obs_properties_create`/`_param` (not used afterwards).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_destroy(props: *mut c_void) {
    if props.is_null() {
        return; // C: `if (props)`
    }
    let Some(cc) = cont_of(props) else {
        return; // C: a double destroy is UB; here a no-op
    };
    free_tree_contents(&cc.handle);
    // Free the root LAST: its handle drop runs the C destroy cascade (the
    // param callback, then the properties in insertion order, each group's
    // content with its group property — the tree's other bridge references
    // are already gone).
    {
        with_cont_map(|m| m.remove(&(props as usize)));
    }
    // SAFETY: `cc` is the box this map entry owned; removed above.
    unsafe { drop(Box::from_raw(cc as *const CContainer as *mut CContainer)) };
}

/// `EXPORT void obs_properties_set_flags(obs_properties_t *props,
/// uint32_t flags)`
///
/// # Safety
/// `props` must be NULL or a live container (NULL is a no-op, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_set_flags(props: *mut c_void, flags: u32) {
    if let Some(cc) = cont_of(props) {
        properties_set_flags(&cc.handle, flags);
    }
}

/// `EXPORT uint32_t obs_properties_get_flags(obs_properties_t *props)`
///
/// # Safety
/// `props` must be NULL or a live container (NULL → 0, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_get_flags(props: *mut c_void) -> u32 {
    cont_of(props)
        .map(|cc| properties_get_flags(&cc.handle))
        .unwrap_or(0)
}

/// `EXPORT void obs_properties_set_param(obs_properties_t *props,
/// void *param, void (*destroy)(void *param))`
///
/// # Safety
/// `props` must be NULL or a live container (NULL is a no-op, C behaviour);
/// `destroy` when non-NULL a live C function (the stored old callback, when
/// both old param and callback are non-NULL, runs now — C R03).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_set_param(
    props: *mut c_void,
    param: *mut c_void,
    destroy: PropertyDestroyFn,
) {
    if let Some(cc) = cont_of(props) {
        properties_set_param(&cc.handle, param, to_destroy_cb(destroy));
    }
}

/// `EXPORT void *obs_properties_get_param(obs_properties_t *props)`
///
/// # Safety
/// `props` must be NULL or a live container (NULL → NULL, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_get_param(props: *mut c_void) -> *mut c_void {
    cont_of(props)
        .map(|cc| properties_get_param(&cc.handle))
        .unwrap_or(std::ptr::null_mut())
}

/// `EXPORT obs_property_t *obs_properties_first(obs_properties_t *props)`
///
/// # Safety
/// `props` must be NULL or a live container (NULL → NULL, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_first(props: *mut c_void) -> *mut c_void {
    let Some(cc) = cont_of(props) else {
        return std::ptr::null_mut();
    };
    properties_first(&cc.handle)
        .map(|h| h.as_ptr() as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

/// `EXPORT obs_property_t *obs_properties_get(obs_properties_t *props,
/// const char *property)`
///
/// # Safety
/// `props` must be NULL or a live container; `property` must be NULL or
/// NUL-terminated (NULL container/name → NULL, C's name case is UB).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_get(
    props: *mut c_void,
    property: *const c_char,
) -> *mut c_void {
    let Some(cc) = cont_of(props) else {
        return std::ptr::null_mut();
    };
    let Some(name) = cstr(property) else {
        return std::ptr::null_mut();
    };
    properties_get(&cc.handle, &name)
        .map(|h| h.as_ptr() as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

/// `EXPORT obs_properties_t *obs_properties_get_parent(obs_properties_t
/// *props)`
///
/// # Safety
/// `props` must be NULL or a live container (NULL / a top container →
/// NULL, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_get_parent(props: *mut c_void) -> *mut c_void {
    let Some(cc) = cont_of(props) else {
        return std::ptr::null_mut();
    };
    properties_get_parent(&cc.handle)
        .map(|parent| parent.as_ptr() as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

/// `EXPORT void obs_properties_remove_by_name(obs_properties_t *props,
/// const char *property)`
///
/// # Safety
/// `props` must be NULL or a live container; `property` must be NULL or
/// NUL-terminated (NULL container/name is a no-op; C's name case is UB).
/// A removed group destroys its content subtree (S-015 R12) — content
/// pointers are not usable afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_remove_by_name(
    props: *mut c_void,
    property: *const c_char,
) {
    let Some(cc) = cont_of(props) else {
        return;
    };
    let Some(name) = cstr(property) else {
        return;
    };
    // Find what the crate will remove (same search) BEFORE the removal so
    // the bridge state can be freed with it.
    let removed = find_removable(&cc.handle, &name);
    properties_remove_by_name(&cc.handle, &name);
    let Some((prop, content)) = removed else {
        return;
    };
    free_prop_ids(&[prop.as_ptr()]);
    if let Some(g) = content {
        // The group property is gone: its content subtree is destroyed now
        // (nested contents first, then the content handle — the crate's
        // drop cascade then runs the param callbacks in C order).
        free_tree_contents(&g);
        free_cont_ids(&[g.as_ptr()]);
    }
}

/// `EXPORT void obs_properties_apply_settings(obs_properties_t *props,
/// obs_data_t *settings)`
///
/// # Safety
/// `props` must be NULL or a live container; `settings` an opaque
/// `obs_data_t *` passed through to the callbacks (never dereferenced
/// here).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_apply_settings(props: *mut c_void, settings: *mut c_void) {
    let Some(cc) = cont_of(props) else {
        return;
    };
    // SAFETY: the handle is an opaque pass-through for the callback duration (S-015 §1).
    let s = unsafe { SettingsHandle::from_ptr(settings) };
    properties_apply_settings(&cc.handle, &s);
}

// ---------------------------------------------------------------------------
// Adding (the R09 pre-check logs exactly like C's `has_prop`)
// ---------------------------------------------------------------------------

/// `EXPORT obs_property_t *obs_properties_add_bool(obs_properties_t *props,
/// const char *name, const char *description)`
///
/// # Safety
/// `props` must be NULL or a live container; `name`/`description` NULL or
/// NUL-terminated (NULL name is UB in C — rejected here).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_bool(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
) -> *mut c_void {
    add_simple(props, name, description, |c, name, desc| {
        properties_add_bool(c, name, desc).map(prop_ptr)
    })
}

/// `EXPORT obs_property_t *obs_properties_add_int(obs_properties_t *props,
/// const char *name, const char *description, int min, int max, int step)`
///
/// # Safety
/// As [`obs_properties_add_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_int(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
    min: c_int,
    max: c_int,
    step: c_int,
) -> *mut c_void {
    add_simple(props, name, description, |c, name, desc| {
        properties_add_int(c, name, desc, min, max, step).map(prop_ptr)
    })
}

/// `EXPORT obs_property_t *obs_properties_add_float(obs_properties_t
/// *props, const char *name, const char *description, double min, double
/// max, double step)`
///
/// # Safety
/// As [`obs_properties_add_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_float(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
    min: f64,
    max: f64,
    step: f64,
) -> *mut c_void {
    add_simple(props, name, description, |c, name, desc| {
        properties_add_float(c, name, desc, min, max, step).map(prop_ptr)
    })
}

/// `EXPORT obs_property_t *obs_properties_add_int_slider(obs_properties_t
/// *props, const char *name, const char *description, int min, int max,
/// int step)`
///
/// # Safety
/// As [`obs_properties_add_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_int_slider(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
    min: c_int,
    max: c_int,
    step: c_int,
) -> *mut c_void {
    add_simple(props, name, description, |c, name, desc| {
        properties_add_int_slider(c, name, desc, min, max, step).map(prop_ptr)
    })
}

/// `EXPORT obs_property_t *obs_properties_add_float_slider(obs_properties_t
/// *props, const char *name, const char *description, double min, double
/// max, double step)`
///
/// # Safety
/// As [`obs_properties_add_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_float_slider(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
    min: f64,
    max: f64,
    step: f64,
) -> *mut c_void {
    add_simple(props, name, description, |c, name, desc| {
        properties_add_float_slider(c, name, desc, min, max, step).map(prop_ptr)
    })
}

/// `EXPORT obs_property_t *obs_properties_add_text(obs_properties_t *props,
/// const char *name, const char *description, enum obs_text_type type)`
///
/// # Safety
/// As [`obs_properties_add_bool`] (`type` never validated, S-015 §3.1).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_text(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
    ty: u32,
) -> *mut c_void {
    add_simple(props, name, description, |c, name, desc| {
        properties_add_text(c, name, desc, TextType::from_raw(ty)).map(prop_ptr)
    })
}

/// `EXPORT obs_property_t *obs_properties_add_path(obs_properties_t *props,
/// const char *name, const char *description, enum obs_path_type type,
/// const char *filter, const char *default_path)`
///
/// # Safety
/// As [`obs_properties_add_bool`] (`filter`/`default_path` borrowed only
/// for the copy).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_path(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
    ty: u32,
    filter: *const c_char,
    default_path: *const c_char,
) -> *mut c_void {
    let Some(cc) = cont_of(props) else {
        return std::ptr::null_mut();
    };
    let Some(name) = cstr(name) else {
        return std::ptr::null_mut();
    };
    if is_dup(&cc.handle, &name) {
        // S-015 R09 (C `contains_prop`).
        log_warning(&format!("Property '{name}' exists"));
        return std::ptr::null_mut();
    }
    let desc = cstr(description);
    let filter = cstr(filter);
    let default_path = cstr(default_path);
    match properties_add_path(
        &cc.handle,
        &name,
        desc.as_deref(),
        PathType::from_raw(ty),
        filter.as_deref(),
        default_path.as_deref(),
    ) {
        Some(h) => {
            // SAFETY: `h` is a freshly added property (its `Rc` identity is not in the map yet).
            unsafe { register_prop(&h, |_| ()) }
        }
        None => std::ptr::null_mut(),
    }
}

/// `EXPORT obs_property_t *obs_properties_add_list(obs_properties_t *props,
/// const char *name, const char *description, enum obs_combo_type type,
/// enum obs_combo_format format)`
///
/// # Safety
/// As [`obs_properties_add_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_list(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
    ty: u32,
    format: u32,
) -> *mut c_void {
    let Some(cc) = cont_of(props) else {
        return std::ptr::null_mut();
    };
    let Some(name) = cstr(name) else {
        return std::ptr::null_mut();
    };
    // C order: the R09 check first, then the editable-format refusal.
    if is_dup(&cc.handle, &name) {
        log_warning(&format!("Property '{name}' exists"));
        return std::ptr::null_mut();
    }
    if ComboType::from_raw(ty) == ComboType::EDITABLE
        && ComboFormat::from_raw(format) != ComboFormat::STRING
    {
        // S-015 R27.
        log_warning(&format!(
            "List '{name}', error: Editable combo boxes must be of the 'string' type"
        ));
        return std::ptr::null_mut();
    }
    let desc = cstr(description);
    match properties_add_list(
        &cc.handle,
        &name,
        desc.as_deref(),
        ComboType::from_raw(ty),
        ComboFormat::from_raw(format),
    ) {
        Some(h) => {
            // SAFETY: `h` is a freshly added property (its `Rc` identity is not in the map yet).
            unsafe { register_prop(&h, |_| ()) }
        }
        None => std::ptr::null_mut(),
    }
}

/// `EXPORT obs_property_t *obs_properties_add_color(obs_properties_t *props,
/// const char *name, const char *description)`
///
/// # Safety
/// As [`obs_properties_add_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_color(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
) -> *mut c_void {
    add_simple(props, name, description, |c, name, desc| {
        properties_add_color(c, name, desc).map(prop_ptr)
    })
}

/// `EXPORT obs_property_t *obs_properties_add_color_alpha(obs_properties_t
/// *props, const char *name, const char *description)`
///
/// # Safety
/// As [`obs_properties_add_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_color_alpha(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
) -> *mut c_void {
    add_simple(props, name, description, |c, name, desc| {
        properties_add_color_alpha(c, name, desc).map(prop_ptr)
    })
}

/// `EXPORT obs_property_t *obs_properties_add_button(obs_properties_t
/// *props, const char *name, const char *text, obs_property_clicked_t
/// callback)` (deprecated in the header, still exported)
///
/// # Safety
/// As [`obs_properties_add_bool`]; `callback` when non-NULL a live C
/// function for the property's lifetime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_button(
    props: *mut c_void,
    name: *const c_char,
    text: *const c_char,
    callback: PropertyClickedFn,
) -> *mut c_void {
    // SAFETY: forwarded contract of `obs_properties_add_button2`.
    unsafe { obs_properties_add_button2(props, name, text, callback, std::ptr::null_mut()) }
}

/// `EXPORT obs_property_t *obs_properties_add_button2(obs_properties_t
/// *props, const char *name, const char *text, obs_property_clicked_t
/// callback, void *priv)`
///
/// # Safety
/// As [`obs_properties_add_button`]; `priv` passed through to the callback
/// (S-015 Q-4: the shared slot).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_button2(
    props: *mut c_void,
    name: *const c_char,
    text: *const c_char,
    callback: PropertyClickedFn,
    priv_: *mut c_void,
) -> *mut c_void {
    let Some(cc) = cont_of(props) else {
        return std::ptr::null_mut();
    };
    let Some(name) = cstr(name) else {
        return std::ptr::null_mut();
    };
    if is_dup(&cc.handle, &name) {
        log_warning(&format!("Property '{name}' exists"));
        return std::ptr::null_mut();
    }
    let desc = cstr(text);
    match properties_add_button2(
        &cc.handle,
        &name,
        desc.as_deref(),
        callback.is_some().then_some(clicked_trampoline),
        priv_,
    ) {
        Some(h) => {
            // SAFETY: `h` is a freshly added property (its `Rc` identity is not in the map yet).
            unsafe { register_prop(&h, |cp| cp.clicked = callback) }
        }
        None => std::ptr::null_mut(),
    }
}

/// `EXPORT obs_property_t *obs_properties_add_font(obs_properties_t *props,
/// const char *name, const char *description)`
///
/// # Safety
/// As [`obs_properties_add_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_font(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
) -> *mut c_void {
    add_simple(props, name, description, |c, name, desc| {
        properties_add_font(c, name, desc).map(prop_ptr)
    })
}

/// `EXPORT obs_property_t *obs_properties_add_editable_list(obs_properties_t
/// *props, const char *name, const char *description, enum
/// obs_editable_list_type type, const char *filter, const char
/// *default_path)`
///
/// # Safety
/// As [`obs_properties_add_path`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_editable_list(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
    ty: u32,
    filter: *const c_char,
    default_path: *const c_char,
) -> *mut c_void {
    let Some(cc) = cont_of(props) else {
        return std::ptr::null_mut();
    };
    let Some(name) = cstr(name) else {
        return std::ptr::null_mut();
    };
    if is_dup(&cc.handle, &name) {
        log_warning(&format!("Property '{name}' exists"));
        return std::ptr::null_mut();
    }
    let desc = cstr(description);
    let filter = cstr(filter);
    let default_path = cstr(default_path);
    match properties_add_editable_list(
        &cc.handle,
        &name,
        desc.as_deref(),
        obs_properties::EditableListType::from_raw(ty),
        filter.as_deref(),
        default_path.as_deref(),
    ) {
        Some(h) => {
            // SAFETY: `h` is a freshly added property (its `Rc` identity is not in the map yet).
            unsafe { register_prop(&h, |_| ()) }
        }
        None => std::ptr::null_mut(),
    }
}

/// `EXPORT obs_property_t *obs_properties_add_frame_rate(obs_properties_t
/// *props, const char *name, const char *description)`
///
/// # Safety
/// As [`obs_properties_add_bool`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_frame_rate(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
) -> *mut c_void {
    add_simple(props, name, description, |c, name, desc| {
        properties_add_frame_rate(c, name, desc).map(prop_ptr)
    })
}

/// `EXPORT obs_property_t *obs_properties_add_group(obs_properties_t *props,
/// const char *name, const char *description, enum obs_group_type type,
/// obs_properties_t *group)`
///
/// Rejections in C order: R09 duplicate name (logged); `group == NULL`;
/// `props == group`; a cycle; the group already adopted elsewhere (D-7,
/// C-UB — the crate refuses silently); a direct child of `group` whose name
/// exists in `props`' top-most tree (R09 warning for the child's name).
///
/// # Safety
/// As [`obs_properties_add_bool`]; `group` NULL or a live container.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_properties_add_group(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
    ty: u32,
    group: *mut c_void,
) -> *mut c_void {
    let Some(cc) = cont_of(props) else {
        return std::ptr::null_mut();
    };
    let Some(name) = cstr(name) else {
        return std::ptr::null_mut();
    };
    if is_dup(&cc.handle, &name) {
        log_warning(&format!("Property '{name}' exists"));
        return std::ptr::null_mut();
    }
    let Some(gc) = cont_of(group) else {
        return std::ptr::null_mut(); // C: `if (!group) return NULL;`
    };
    if gc.handle.as_ptr() == cc.handle.as_ptr() {
        return std::ptr::null_mut(); // C: `if (props == group)`
    }
    if tree_contains(&gc.handle, &cc.handle) {
        return std::ptr::null_mut(); // C `check_property_group_recursion`
    }
    if properties_get_parent(&gc.handle).is_some() {
        return std::ptr::null_mut(); // D-7 (C-UB; the crate refuses silently)
    }
    // C `check_property_group_duplicates`: the group's DIRECT children, in
    // order, against the top-most tree — the first hit logs the child's
    // name and refuses.
    for q in direct_children(&gc.handle) {
        let n = property_name(&q);
        if is_dup(&cc.handle, &n) {
            log_warning(&format!("Property '{n}' exists"));
            return std::ptr::null_mut();
        }
    }
    let desc = cstr(description);
    match properties_add_group(
        &cc.handle,
        &name,
        desc.as_deref(),
        GroupType::from_raw(ty),
        &gc.handle,
    ) {
        Some(h) => {
            // SAFETY: `h` is a freshly added property (its `Rc` identity is not in the map yet).
            unsafe { register_prop(&h, |_| ()) }
        }
        None => std::ptr::null_mut(),
    }
}

/// The direct children of `c`, in insertion order.
fn direct_children(c: &ObsProperties) -> Vec<ObsProperty> {
    let mut out = vec![];
    let mut p = properties_first(c);
    while p.is_some() {
        let q = p.clone().unwrap();
        out.push(q);
        if !property_next(&mut p) {
            break;
        }
    }
    out
}

/// The shared `add_*` shape: NULL container → NULL; NULL name → NULL (C is
/// UB); R09 pre-check (log + NULL); the kind-specific crate call; register
/// the box.
fn add_simple(
    props: *mut c_void,
    name: *const c_char,
    description: *const c_char,
    add: impl FnOnce(&ObsProperties, &str, Option<&str>) -> Option<*mut c_void>,
) -> *mut c_void {
    let Some(cc) = cont_of(props) else {
        return std::ptr::null_mut();
    };
    let Some(name) = cstr(name) else {
        return std::ptr::null_mut();
    };
    if is_dup(&cc.handle, &name) {
        log_warning(&format!("Property '{name}' exists"));
        return std::ptr::null_mut();
    }
    let desc = cstr(description);
    // The closure captures `props`/`name`/`desc` — all live for the call.
    add(&cc.handle, &name, desc.as_deref()).unwrap_or(std::ptr::null_mut())
}

/// Register a crate handle's box and return its C pointer (the `add`
/// closures' tail).
fn prop_ptr(h: ObsProperty) -> *mut c_void {
    // SAFETY: `h` was just added — its identity is not in the map yet.
    unsafe { register_prop(&h, |_| ()) }
}

// ---------------------------------------------------------------------------
// Callbacks
// ---------------------------------------------------------------------------

/// `EXPORT void obs_property_set_modified_callback(obs_property_t *p,
/// obs_property_modified_t modified)`
///
/// # Safety
/// `p` NULL or a live property (NULL is a no-op, C behaviour); `modified`
/// when non-NULL a live C function for the property's lifetime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_set_modified_callback(
    p: *mut c_void,
    modified: PropertyModifiedFn,
) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    let h = cp.handle.clone();
    property_set_modified_callback(&h, modified.is_some().then_some(modified_trampoline));
    cp.modified = modified;
}

/// `EXPORT void obs_property_set_modified_callback2(obs_property_t *p,
/// obs_property_modified2_t modified, void *priv)`
///
/// # Safety
/// As [`obs_property_set_modified_callback`] (the `priv` slot is replaced
/// unconditionally, S-015 Q-4).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_set_modified_callback2(
    p: *mut c_void,
    modified: PropertyModified2Fn,
    priv_: *mut c_void,
) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    let h = cp.handle.clone();
    property_set_modified_callback2(
        &h,
        modified.is_some().then_some(modified2_trampoline),
        priv_,
    );
    cp.modified2 = modified;
}

/// `EXPORT bool obs_property_modified(obs_property_t *p, obs_data_t
/// *settings)`
///
/// # Safety
/// `p` NULL or a live property (NULL → false, C behaviour); `settings`
/// opaque, passed through to the callback.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_modified(p: *mut c_void, settings: *mut c_void) -> bool {
    let Some(cp) = prop_of(p) else {
        return false;
    };
    // SAFETY: opaque pass-through for the callback duration.
    let s = unsafe { SettingsHandle::from_ptr(settings) };
    property_modified(&cp.handle, &s)
}

/// `EXPORT bool obs_property_button_clicked(obs_property_t *p, void *obj)`
///
/// # Safety
/// `p` NULL or a live property; `obj` NULL or a live C
/// `struct obs_context_data` (only its `data` field is read, at byte 16).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_button_clicked(p: *mut c_void, obj: *mut c_void) -> bool {
    let Some(cp) = prop_of(p) else {
        return false; // C: `if (p)`
    };
    // SAFETY: a live C `struct obs_context_data` (the caller's contract); reading the `data` prefix (24 bytes) fits the real struct.
    let data = if obj.is_null() {
        std::ptr::null_mut()
    } else {
        // SAFETY: `obj` is a live C `struct obs_context_data` (the caller's contract); reading the `data` field (offset 16) fits the real struct.
        unsafe { (*(obj as *const ContextData)).data }
    };
    property_button_clicked(&cp.handle, data)
}

// ---------------------------------------------------------------------------
// Shared accessors and setters
// ---------------------------------------------------------------------------

/// `EXPORT void obs_property_set_visible(obs_property_t *p, bool visible)`
///
/// # Safety
/// `p` NULL or a live property (NULL is a no-op, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_set_visible(p: *mut c_void, visible: bool) {
    if let Some(cp) = prop_of(p) {
        property_set_visible(&cp.handle, visible);
    }
}

/// `EXPORT void obs_property_set_enabled(obs_property_t *p, bool enabled)`
///
/// # Safety
/// As [`obs_property_set_visible`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_set_enabled(p: *mut c_void, enabled: bool) {
    if let Some(cp) = prop_of(p) {
        property_set_enabled(&cp.handle, enabled);
    }
}

/// `EXPORT void obs_property_set_description(obs_property_t *p, const char
/// *description)`
///
/// # Safety
/// `p` NULL or a live property (NULL is a no-op, C behaviour);
/// `description` NULL or NUL-terminated (NULL / empty stores NULL, C).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_set_description(p: *mut c_void, description: *const c_char) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    property_set_description(&cp.handle, cstr(description).as_deref());
    // SAFETY: refresh the C copy (old freed in the swap).
    let new = unsafe { store(property_description(&cp.handle).as_deref()) };
    // SAFETY: `cp.desc` is a bridge-allocated duplicate (or NULL — `bfree` of NULL is a no-op); freed exactly once.
    unsafe { bfree(cp.desc) };
    cp.desc = new;
}

/// `EXPORT void obs_property_set_long_description(obs_property_t *p, const
/// char *long_description)`
///
/// # Safety
/// As [`obs_property_set_description`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_set_long_description(
    p: *mut c_void,
    long_description: *const c_char,
) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    property_set_long_description(&cp.handle, cstr(long_description).as_deref());
    // SAFETY: refresh the C copy.
    let new = unsafe { store(property_long_description(&cp.handle).as_deref()) };
    // SAFETY: `cp.long_desc` is a bridge-allocated duplicate (or NULL — `bfree` of NULL is a no-op); freed exactly once.
    unsafe { bfree(cp.long_desc) };
    cp.long_desc = new;
}

/// `EXPORT const char *obs_property_name(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL → NULL, C behaviour). The pointer is
/// stable until the property is destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_name(p: *mut c_void) -> *const c_char {
    prop_of(p).map(|cp| cp.name).unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT const char *obs_property_description(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_name`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_description(p: *mut c_void) -> *const c_char {
    prop_of(p).map(|cp| cp.desc).unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT const char *obs_property_long_description(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_name`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_long_description(p: *mut c_void) -> *const c_char {
    prop_of(p)
        .map(|cp| cp.long_desc)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT enum obs_property_type obs_property_get_type(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL → INVALID, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_get_type(p: *mut c_void) -> u32 {
    prop_of(p)
        .map(|cp| property_get_type(&cp.handle).as_raw())
        .unwrap_or(0)
}

/// `EXPORT bool obs_property_enabled(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL → false, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_enabled(p: *mut c_void) -> bool {
    prop_of(p)
        .map(|cp| property_enabled(&cp.handle))
        .unwrap_or(false)
}

/// `EXPORT bool obs_property_visible(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_enabled`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_visible(p: *mut c_void) -> bool {
    prop_of(p)
        .map(|cp| property_visible(&cp.handle))
        .unwrap_or(false)
}

/// `EXPORT bool obs_property_next(obs_property_t **p)`
///
/// # Safety
/// `p` must be a writable pointer to a property pointer this bridge
/// returned (or NULL) — C is UB on a dangling entry, the port stops the
/// iteration there.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_next(p: *mut *mut c_void) -> bool {
    if p.is_null() {
        return false; // C: UB; rejected
    }
    // SAFETY: the caller contract — a writable slot holding a pointer this bridge returned (or NULL).
    let cur = unsafe { *p };
    if cur.is_null() {
        return false; // C: `!*p` → false
    }
    let Some(cp) = prop_of(cur) else {
        // SAFETY: same slot.
        unsafe { *p = std::ptr::null_mut() };
        return false; // C: dangling → UB; stop
    };
    let mut h = Some(cp.handle.clone());
    if property_next(&mut h) {
        // A handle from `property_next` always resolves: every live
        // property is registered (the map lookup below is the assertion).
        let h = h.expect("property_next returned true with None");
        let identity = h.as_ptr() as *mut c_void;
        assert!(prop_of(identity).is_some(), "live property unregistered");
        // SAFETY: `p` is the caller's out slot (C `obs_property_next` contract).
        unsafe { *p = identity };
        true
    } else {
        // SAFETY: same slot.
        unsafe { *p = std::ptr::null_mut() };
        false
    }
}

// ---------------------------------------------------------------------------
// Kind accessors and setters
// ---------------------------------------------------------------------------

/// `EXPORT void obs_property_int_set_suffix(obs_property_t *p, const char
/// *suffix)`
///
/// # Safety
/// `p` NULL or a live property (NULL is a no-op, C behaviour); `suffix`
/// NULL or NUL-terminated (a non-INT property is a no-op, C).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_int_set_suffix(p: *mut c_void, suffix: *const c_char) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    property_int_set_suffix(&cp.handle, cstr(suffix).as_deref());
    if property_get_type(&cp.handle) != PropType::INT {
        return; // C `get_int_data` — a non-INT is a no-op (slot untouched)
    }
    // SAFETY: refresh the C copy.
    let new = unsafe { store(property_int_suffix(&cp.handle).as_deref()) };
    // SAFETY: `cp.suffix` is a bridge-allocated duplicate (or NULL — `bfree` of NULL is a no-op); freed exactly once.
    unsafe { bfree(cp.suffix) };
    cp.suffix = new;
}

/// `EXPORT void obs_property_float_set_suffix(obs_property_t *p, const
/// char *suffix)`
///
/// # Safety
/// As [`obs_property_int_set_suffix`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_float_set_suffix(p: *mut c_void, suffix: *const c_char) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    property_float_set_suffix(&cp.handle, cstr(suffix).as_deref());
    if property_get_type(&cp.handle) != PropType::FLOAT {
        return;
    }
    // SAFETY: refresh the C copy.
    let new = unsafe { store(property_float_suffix(&cp.handle).as_deref()) };
    // SAFETY: `cp.suffix` is a bridge-allocated duplicate (or NULL — `bfree` of NULL is a no-op); freed exactly once.
    unsafe { bfree(cp.suffix) };
    cp.suffix = new;
}

/// `EXPORT void obs_property_int_set_limits(obs_property_t *p, int min,
/// int max, int step)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-INT is a no-op, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_int_set_limits(
    p: *mut c_void,
    min: c_int,
    max: c_int,
    step: c_int,
) {
    if let Some(cp) = prop_of(p) {
        property_int_set_limits(&cp.handle, min, max, step);
    }
}

/// `EXPORT void obs_property_float_set_limits(obs_property_t *p, double
/// min, double max, double step)`
///
/// # Safety
/// As [`obs_property_int_set_limits`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_float_set_limits(
    p: *mut c_void,
    min: f64,
    max: f64,
    step: f64,
) {
    if let Some(cp) = prop_of(p) {
        property_float_set_limits(&cp.handle, min, max, step);
    }
}

/// `EXPORT int obs_property_int_min(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-INT → 0, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_int_min(p: *mut c_void) -> c_int {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::INT)
        .map(|cp| property_int_min(&cp.handle))
        .unwrap_or(0)
}

/// `EXPORT int obs_property_int_max(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_int_min`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_int_max(p: *mut c_void) -> c_int {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::INT)
        .map(|cp| property_int_max(&cp.handle))
        .unwrap_or(0)
}

/// `EXPORT int obs_property_int_step(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_int_min`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_int_step(p: *mut c_void) -> c_int {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::INT)
        .map(|cp| property_int_step(&cp.handle))
        .unwrap_or(0)
}

/// `EXPORT enum obs_property_int_type obs_property_int_type(obs_property_t
/// *p)`
///
/// # Safety
/// As [`obs_property_int_min`] (NULL / a non-INT → DEFAULT, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_int_type(p: *mut c_void) -> u32 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::INT)
        .map(|cp| property_int_type(&cp.handle) as u32)
        .unwrap_or(0)
}

/// `EXPORT double obs_property_float_min(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-FLOAT → 0.0, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_float_min(p: *mut c_void) -> f64 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::FLOAT)
        .map(|cp| property_float_min(&cp.handle))
        .unwrap_or(0.0)
}

/// `EXPORT double obs_property_float_max(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_float_min`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_float_max(p: *mut c_void) -> f64 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::FLOAT)
        .map(|cp| property_float_max(&cp.handle))
        .unwrap_or(0.0)
}

/// `EXPORT double obs_property_float_step(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_float_min`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_float_step(p: *mut c_void) -> f64 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::FLOAT)
        .map(|cp| property_float_step(&cp.handle))
        .unwrap_or(0.0)
}

/// `EXPORT enum obs_property_float_type obs_property_float_type(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_float_min`] (NULL / a non-FLOAT → DEFAULT, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_float_type(p: *mut c_void) -> u32 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::FLOAT)
        .map(|cp| property_float_type(&cp.handle) as u32)
        .unwrap_or(0)
}

/// `EXPORT void obs_property_text_set_monospace(obs_property_t *p, bool monospace)`
///
/// # Safety
/// `p` NULL or a live property (NULL is a no-op, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_text_set_monospace(p: *mut c_void, monospace: bool) {
    if let Some(cp) = prop_of(p) {
        property_text_set_monospace(&cp.handle, monospace);
    }
}

/// `EXPORT bool obs_property_text_monospace(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-TEXT → false, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_text_monospace(p: *mut c_void) -> bool {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::TEXT)
        .map(|cp| property_text_monospace(&cp.handle))
        .unwrap_or(false)
}

/// `EXPORT enum obs_text_type obs_property_text_type(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_text_monospace`] (NULL / a non-TEXT → DEFAULT, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_text_type(p: *mut c_void) -> u32 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::TEXT)
        .map(|cp| property_text_type(&cp.handle).as_raw())
        .unwrap_or(0)
}

/// `EXPORT void obs_property_text_set_info_type(obs_property_t *p, enum obs_text_info_type type)`
///
/// # Safety
/// As [`obs_property_text_set_monospace`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_text_set_info_type(p: *mut c_void, ty: u32) {
    if let Some(cp) = prop_of(p) {
        property_text_set_info_type(&cp.handle, TextInfoType::from_raw(ty));
    }
}

/// `EXPORT enum obs_text_info_type obs_property_text_info_type(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_text_monospace`] (NULL / a non-TEXT → NORMAL, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_text_info_type(p: *mut c_void) -> u32 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::TEXT)
        .map(|cp| property_text_info_type(&cp.handle).as_raw())
        .unwrap_or(0)
}

/// `EXPORT void obs_property_text_set_info_word_wrap(obs_property_t *p, bool word_wrap)`
///
/// # Safety
/// As [`obs_property_text_set_monospace`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_text_set_info_word_wrap(p: *mut c_void, word_wrap: bool) {
    if let Some(cp) = prop_of(p) {
        property_text_set_info_word_wrap(&cp.handle, word_wrap);
    }
}

/// `EXPORT bool obs_property_text_info_word_wrap(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_text_monospace`] (NULL / a non-TEXT → true, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_text_info_word_wrap(p: *mut c_void) -> bool {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::TEXT)
        .map(|cp| property_text_info_word_wrap(&cp.handle))
        .unwrap_or(true)
}

/// `EXPORT enum obs_path_type obs_property_path_type(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-PATH → DIRECTORY, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_path_type(p: *mut c_void) -> u32 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::PATH)
        .map(|cp| property_path_type(&cp.handle).as_raw())
        .unwrap_or(2) // OBS_PATH_DIRECTORY (FILE=0, FILE_SAVE=1, DIRECTORY=2)
}

/// `EXPORT const char *obs_property_path_filter(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-PATH → NULL, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_path_filter(p: *mut c_void) -> *const c_char {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::PATH)
        .map(|cp| cp.filter)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT const char *obs_property_path_default_path(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_path_filter`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_path_default_path(p: *mut c_void) -> *const c_char {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::PATH)
        .map(|cp| cp.default_path)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT enum obs_combo_type obs_property_list_type(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-LIST → INVALID, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_type(p: *mut c_void) -> u32 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::LIST)
        .map(|cp| property_list_type(&cp.handle).as_raw())
        .unwrap_or(0) // OBS_COMBO_TYPE_INVALID
}

/// `EXPORT enum obs_combo_format obs_property_list_format(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_list_type`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_format(p: *mut c_void) -> u32 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::LIST)
        .map(|cp| property_list_format(&cp.handle).as_raw())
        .unwrap_or(0) // OBS_COMBO_FORMAT_INVALID
}

/// `EXPORT size_t obs_property_list_add_string(obs_property_t *p, const char *name, const char *val)`
///
/// Returns the item index; 0 on the S-015 Q-3 format refusal
/// (indistinguishable from index 0 — documented quirk).
///
/// # Safety
/// `p` NULL or a live property (NULL → 0, C behaviour); `name`/`val` NULL
/// or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_add_string(
    p: *mut c_void,
    name: *const c_char,
    val: *const c_char,
) -> usize {
    let Some(cp) = prop_of_mut(p) else {
        return 0;
    };
    let n = cstr(name);
    let v = cstr(val);
    let r = property_list_add_string(&cp.handle, n.as_deref(), v.as_deref());
    // C's `add_item` stores only the new item (S-015 §3.3); the crate's
    // guard is the same format check (Q-3 makes the return value
    // ambiguous).
    if property_list_format(&cp.handle) == ComboFormat::STRING {
        push_item(cp, n.as_deref(), v.as_deref());
    }
    r
}

/// `EXPORT size_t obs_property_list_add_bool(obs_property_t *p, const char *name, bool val)`
///
/// # Safety
/// As [`obs_property_list_add_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_add_bool(
    p: *mut c_void,
    name: *const c_char,
    val: bool,
) -> usize {
    let Some(cp) = prop_of_mut(p) else {
        return 0;
    };
    let n = cstr(name);
    let r = property_list_add_bool(&cp.handle, n.as_deref(), val as i32);
    // C's `add_item` stores only the new item (S-015 §3.3); `val` is NULL
    // for a BOOL list (C's `item.str`).
    if property_list_format(&cp.handle) == ComboFormat::BOOL {
        push_item(cp, n.as_deref(), None);
    }
    r
}

/// `EXPORT size_t obs_property_list_add_int(obs_property_t *p, const char *name, long long val)`
///
/// # Safety
/// As [`obs_property_list_add_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_add_int(
    p: *mut c_void,
    name: *const c_char,
    val: i64,
) -> usize {
    let Some(cp) = prop_of_mut(p) else {
        return 0;
    };
    let n = cstr(name);
    let r = property_list_add_int(&cp.handle, n.as_deref(), val);
    // C's `add_item` stores only the new item (S-015 §3.3); `val` is NULL
    // for an INT list (C's `item.str`).
    if property_list_format(&cp.handle) == ComboFormat::INT {
        push_item(cp, n.as_deref(), None);
    }
    r
}

/// `EXPORT size_t obs_property_list_add_float(obs_property_t *p, const char *name, double val)`
///
/// # Safety
/// As [`obs_property_list_add_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_add_float(
    p: *mut c_void,
    name: *const c_char,
    val: f64,
) -> usize {
    let Some(cp) = prop_of_mut(p) else {
        return 0;
    };
    let n = cstr(name);
    let r = property_list_add_float(&cp.handle, n.as_deref(), val);
    // C's `add_item` stores only the new item (S-015 §3.3); `val` is NULL
    // for a FLOAT list (C's `item.str`).
    if property_list_format(&cp.handle) == ComboFormat::FLOAT {
        push_item(cp, n.as_deref(), None);
    }
    r
}

/// `EXPORT void obs_property_list_insert_string(obs_property_t *p, const char *name, const char *val, size_t idx)`
///
/// # Safety
/// As [`obs_property_list_add_string`] (`idx` beyond the end is a no-op,
/// S-015 D-5).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_insert_string(
    p: *mut c_void,
    idx: usize,
    name: *const c_char,
    val: *const c_char,
) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    let n = cstr(name);
    let v = cstr(val);
    // C's `insert_item` stores only the new item (S-015 §3.3); the
    // crate's guard is the same format + `idx <= count` check (D-5).
    if property_list_format(&cp.handle) == ComboFormat::STRING
        && idx <= property_list_item_count(&cp.handle)
    {
        insert_item(cp, idx, n.as_deref(), v.as_deref());
    }
    property_list_insert_string(&cp.handle, idx, n.as_deref(), v.as_deref());
}

/// `EXPORT void obs_property_list_insert_bool(obs_property_t *p, const char *name, bool val, size_t idx)`
///
/// # Safety
/// As [`obs_property_list_insert_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_insert_bool(
    p: *mut c_void,
    idx: usize,
    name: *const c_char,
    val: bool,
) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    let n = cstr(name);
    // C's `insert_item` stores only the new item (S-015 §3.3); `val` is
    // NULL for a BOOL list (C's `item.str`).
    if property_list_format(&cp.handle) == ComboFormat::BOOL
        && idx <= property_list_item_count(&cp.handle)
    {
        insert_item(cp, idx, n.as_deref(), None);
    }
    property_list_insert_bool(&cp.handle, idx, n.as_deref(), val as i32);
}

/// `EXPORT void obs_property_list_insert_int(obs_property_t *p, const char *name, long long val, size_t idx)`
///
/// # Safety
/// As [`obs_property_list_insert_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_insert_int(
    p: *mut c_void,
    idx: usize,
    name: *const c_char,
    val: i64,
) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    let n = cstr(name);
    // C's `insert_item` stores only the new item (S-015 §3.3); `val` is
    // NULL for an INT list (C's `item.str`).
    if property_list_format(&cp.handle) == ComboFormat::INT
        && idx <= property_list_item_count(&cp.handle)
    {
        insert_item(cp, idx, n.as_deref(), None);
    }
    property_list_insert_int(&cp.handle, idx, n.as_deref(), val);
}

/// `EXPORT void obs_property_list_insert_float(obs_property_t *p, const char *name, double val, size_t idx)`
///
/// # Safety
/// As [`obs_property_list_insert_string`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_insert_float(
    p: *mut c_void,
    idx: usize,
    name: *const c_char,
    val: f64,
) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    let n = cstr(name);
    // C's `insert_item` stores only the new item (S-015 §3.3); `val` is
    // NULL for a FLOAT list (C's `item.str`).
    if property_list_format(&cp.handle) == ComboFormat::FLOAT
        && idx <= property_list_item_count(&cp.handle)
    {
        insert_item(cp, idx, n.as_deref(), None);
    }
    property_list_insert_float(&cp.handle, idx, n.as_deref(), val);
}

/// `EXPORT const char *obs_property_list_item_name(obs_property_t *p, size_t idx)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-LIST / out of range → NULL,
/// C behaviour — C's out-of-range read is UB, the port returns NULL).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_item_name(p: *mut c_void, idx: usize) -> *const c_char {
    let Some(cp) = prop_of(p) else {
        return std::ptr::null_mut();
    };
    if property_get_type(&cp.handle) != PropType::LIST {
        return std::ptr::null_mut();
    }
    cp.items
        .get(idx)
        .map(|(n, _)| *n)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT const char *obs_property_list_item_string(obs_property_t *p, size_t idx)`
///
/// # Safety
/// As [`obs_property_list_item_name`] (a non-STRING list → NULL, C).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_item_string(
    p: *mut c_void,
    idx: usize,
) -> *const c_char {
    let Some(cp) = prop_of(p) else {
        return std::ptr::null_mut();
    };
    if property_get_type(&cp.handle) != PropType::LIST {
        return std::ptr::null_mut();
    }
    if property_list_format(&cp.handle) != ComboFormat::STRING {
        return std::ptr::null_mut();
    }
    cp.items
        .get(idx)
        .map(|(_, v)| *v)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT long long obs_property_list_item_int(obs_property_t *p, size_t idx)`
///
/// # Safety
/// As [`obs_property_list_item_name`] (NULL / wrong format / out of range → 0, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_item_int(p: *mut c_void, idx: usize) -> i64 {
    let Some(cp) = prop_of(p) else {
        return 0;
    };
    if property_get_type(&cp.handle) != PropType::LIST {
        return 0;
    }
    if property_list_format(&cp.handle) != ComboFormat::INT {
        return 0;
    }
    if idx >= property_list_item_count(&cp.handle) {
        return 0; // C: an out-of-range read is UB; the port reads nothing
    }
    property_list_item_int(&cp.handle, idx)
}

/// `EXPORT double obs_property_list_item_float(obs_property_t *p, size_t idx)`
///
/// # Safety
/// As [`obs_property_list_item_int`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_item_float(p: *mut c_void, idx: usize) -> f64 {
    let Some(cp) = prop_of(p) else {
        return 0.0;
    };
    if property_get_type(&cp.handle) != PropType::LIST {
        return 0.0;
    }
    if property_list_format(&cp.handle) != ComboFormat::FLOAT {
        return 0.0;
    }
    if idx >= property_list_item_count(&cp.handle) {
        return 0.0;
    }
    property_list_item_float(&cp.handle, idx)
}

/// `EXPORT bool obs_property_list_item_bool(obs_property_t *p, size_t idx)`
///
/// # Safety
/// As [`obs_property_list_item_int`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_item_bool(p: *mut c_void, idx: usize) -> bool {
    let Some(cp) = prop_of(p) else {
        return false;
    };
    if property_get_type(&cp.handle) != PropType::LIST {
        return false;
    }
    if property_list_format(&cp.handle) != ComboFormat::BOOL {
        return false;
    }
    if idx >= property_list_item_count(&cp.handle) {
        return false;
    }
    property_list_item_bool(&cp.handle, idx)
}

/// `EXPORT size_t obs_property_list_item_count(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-LIST → 0, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_item_count(p: *mut c_void) -> usize {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::LIST)
        .map(|cp| property_list_item_count(&cp.handle))
        .unwrap_or(0)
}

/// `EXPORT void obs_property_list_item_remove(obs_property_t *p, size_t idx)`
///
/// # Safety
/// `p` NULL or a live property (NULL is a no-op, C behaviour; an
/// out-of-range `idx` is UB in C — the port no-ops).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_item_remove(p: *mut c_void, idx: usize) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    property_list_item_remove(&cp.handle, idx);
    // C frees only the removed item (S-015 §3.3).
    remove_item(cp, idx);
}

/// `EXPORT void obs_property_list_clear(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_list_item_remove`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_clear(p: *mut c_void) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    property_list_clear(&cp.handle);
    // C frees every item (S-015 §3.3).
    clear_items(cp);
}

/// `EXPORT bool obs_property_list_item_disabled(obs_property_t *p, size_t idx)`
///
/// # Safety
/// As [`obs_property_list_item_name`] (NULL / a non-LIST / out of range →
/// false, C behaviour — C's out-of-range read is UB, the port returns
/// false).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_item_disabled(p: *mut c_void, idx: usize) -> bool {
    let Some(cp) = prop_of(p) else {
        return false;
    };
    if property_get_type(&cp.handle) != PropType::LIST {
        return false;
    }
    if idx >= property_list_item_count(&cp.handle) {
        return false;
    }
    property_list_item_disabled(&cp.handle, idx)
}

/// `EXPORT void obs_property_list_item_disable(obs_property_t *p, size_t idx, bool disabled)`
///
/// # Safety
/// As [`obs_property_list_item_remove`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_list_item_disable(
    p: *mut c_void,
    idx: usize,
    disabled: bool,
) {
    if let Some(cp) = prop_of(p) {
        property_list_item_disable(&cp.handle, idx, disabled);
    }
}

/// `EXPORT const char *obs_property_int_suffix(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-INT → NULL, C behaviour). The
/// pointer is stable until the suffix is changed or the property destroyed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_int_suffix(p: *mut c_void) -> *const c_char {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::INT)
        .map(|cp| cp.suffix)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT const char *obs_property_float_suffix(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_int_suffix`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_float_suffix(p: *mut c_void) -> *const c_char {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::FLOAT)
        .map(|cp| cp.suffix)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT enum obs_editable_list_type obs_property_editable_list_type(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-EDITABLE_LIST → INVALID, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_editable_list_type(p: *mut c_void) -> u32 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::EDITABLE_LIST)
        .map(|cp| property_editable_list_type(&cp.handle).as_raw())
        .unwrap_or(0) // C default: OBS_EDITABLE_LIST_STRINGS
}

/// `EXPORT const char *obs_property_editable_list_filter(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_path_filter`] (a non-EDITABLE_LIST → NULL, C).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_editable_list_filter(p: *mut c_void) -> *const c_char {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::EDITABLE_LIST)
        .map(|cp| cp.filter)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT const char *obs_property_editable_list_default_path(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_editable_list_filter`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_editable_list_default_path(p: *mut c_void) -> *const c_char {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::EDITABLE_LIST)
        .map(|cp| cp.default_path)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

fn to_c_fps(f: MediaFps) -> MediaFramesPerSecond {
    MediaFramesPerSecond {
        numerator: f.numerator,
        denominator: f.denominator,
    }
}

fn to_crate_fps(f: MediaFramesPerSecond) -> MediaFps {
    MediaFps {
        numerator: f.numerator,
        denominator: f.denominator,
    }
}

/// `EXPORT size_t obs_property_frame_rate_options_count(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-FRAME_RATE → 0, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_options_count(p: *mut c_void) -> usize {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::FRAME_RATE)
        .map(|cp| frame_rate_options_count(&cp.handle))
        .unwrap_or(0)
}

/// `EXPORT const char *obs_property_frame_rate_option_name(obs_property_t *p, size_t idx)`
///
/// # Safety
/// As [`obs_property_list_item_name`] (a non-FRAME_RATE → NULL, C).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_option_name(
    p: *mut c_void,
    idx: usize,
) -> *const c_char {
    let Some(cp) = prop_of(p) else {
        return std::ptr::null_mut();
    };
    if property_get_type(&cp.handle) != PropType::FRAME_RATE {
        return std::ptr::null_mut();
    }
    cp.options
        .get(idx)
        .map(|(n, _)| *n)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT const char *obs_property_frame_rate_option_description(obs_property_t *p, size_t idx)`
///
/// # Safety
/// As [`obs_property_frame_rate_option_name`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_option_description(
    p: *mut c_void,
    idx: usize,
) -> *const c_char {
    let Some(cp) = prop_of(p) else {
        return std::ptr::null_mut();
    };
    if property_get_type(&cp.handle) != PropType::FRAME_RATE {
        return std::ptr::null_mut();
    }
    cp.options
        .get(idx)
        .map(|(_, d)| *d)
        .unwrap_or(std::ptr::null_mut()) as *const c_char
}

/// `EXPORT size_t obs_property_frame_rate_option_add(obs_property_t *p, const char *name, const char *desc)`
///
/// Returns the option index; `SIZE_MAX` on a non-FRAME_RATE (S-015 D-5).
///
/// # Safety
/// `p` NULL or a live property (NULL → `SIZE_MAX`, C behaviour);
/// `name`/`desc` NULL or NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_option_add(
    p: *mut c_void,
    name: *const c_char,
    desc: *const c_char,
) -> usize {
    let Some(cp) = prop_of_mut(p) else {
        return usize::MAX;
    };
    let n = cstr(name);
    let d = cstr(desc);
    let r = prop_option_add(&cp.handle, n.as_deref(), d.as_deref());
    // C stores only the new option (S-015 §3.3); the crate's guard is the
    // same type check.
    if property_get_type(&cp.handle) == PropType::FRAME_RATE {
        push_option(cp, n.as_deref(), d.as_deref());
    }
    r
}

/// `EXPORT void obs_property_frame_rate_option_insert(obs_property_t *p, const char *name, const char *desc, size_t idx)`
///
/// # Safety
/// As [`obs_property_frame_rate_option_add`] (`idx` beyond the end is a
/// no-op, S-015 D-5).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_option_insert(
    p: *mut c_void,
    idx: usize,
    name: *const c_char,
    desc: *const c_char,
) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    let n = cstr(name);
    let d = cstr(desc);
    // C stores only the new option (S-015 §3.3); the crate's guard is the
    // same type + `idx <= count` check (D-5).
    if property_get_type(&cp.handle) == PropType::FRAME_RATE
        && idx <= frame_rate_options_count(&cp.handle)
    {
        insert_option(cp, idx, n.as_deref(), d.as_deref());
    }
    prop_option_insert(&cp.handle, idx, n.as_deref(), d.as_deref());
}

/// `EXPORT void obs_property_frame_rate_options_clear(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_frame_rate_option_add`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_options_clear(p: *mut c_void) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    frame_rate_options_clear(&cp.handle);
    // C frees every option (S-015 §3.3).
    clear_options(cp);
}

/// `EXPORT size_t obs_property_frame_rate_fps_ranges_count(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_frame_rate_options_count`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_fps_ranges_count(p: *mut c_void) -> usize {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::FRAME_RATE)
        .map(|cp| frame_rate_fps_ranges_count(&cp.handle))
        .unwrap_or(0)
}

/// `EXPORT struct media_frames_per_second obs_property_frame_rate_fps_range_min(obs_property_t *p, size_t idx)`
///
/// # Safety
/// As [`obs_property_frame_rate_options_count`] (NULL / a non-FRAME_RATE / out of range → {0,0}, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_fps_range_min(
    p: *mut c_void,
    idx: usize,
) -> MediaFramesPerSecond {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::FRAME_RATE)
        .map(|cp| to_c_fps(frame_rate_fps_range_min(&cp.handle, idx)))
        .unwrap_or(MediaFramesPerSecond {
            numerator: 0,
            denominator: 0,
        })
}

/// `EXPORT struct media_frames_per_second obs_property_frame_rate_fps_range_max(obs_property_t *p, size_t idx)`
///
/// # Safety
/// As [`obs_property_frame_rate_fps_range_min`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_fps_range_max(
    p: *mut c_void,
    idx: usize,
) -> MediaFramesPerSecond {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::FRAME_RATE)
        .map(|cp| to_c_fps(frame_rate_fps_range_max(&cp.handle, idx)))
        .unwrap_or(MediaFramesPerSecond {
            numerator: 0,
            denominator: 0,
        })
}

/// `EXPORT size_t obs_property_frame_rate_fps_range_add(obs_property_t *p, struct media_frames_per_second min, struct media_frames_per_second max)`
///
/// Returns the range index; `SIZE_MAX` on a non-FRAME_RATE (S-015 D-5).
///
/// # Safety
/// As [`obs_property_frame_rate_options_count`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_fps_range_add(
    p: *mut c_void,
    min: MediaFramesPerSecond,
    max: MediaFramesPerSecond,
) -> usize {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::FRAME_RATE)
        .map(|cp| prop_fps_range_add(&cp.handle, to_crate_fps(min), to_crate_fps(max)))
        .unwrap_or(usize::MAX)
}

/// `EXPORT void obs_property_frame_rate_fps_range_insert(obs_property_t *p, struct media_frames_per_second min, struct media_frames_per_second max, size_t idx)`
///
/// # Safety
/// As [`obs_property_frame_rate_fps_range_add`] (`idx` beyond the end is a
/// no-op, S-015 D-5).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_fps_range_insert(
    p: *mut c_void,
    idx: usize,
    min: MediaFramesPerSecond,
    max: MediaFramesPerSecond,
) {
    if let Some(cp) = prop_of(p) {
        prop_fps_range_insert(&cp.handle, idx, to_crate_fps(min), to_crate_fps(max));
    }
}

/// `EXPORT void obs_property_frame_rate_fps_ranges_clear(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_frame_rate_fps_range_add`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_fps_ranges_clear(p: *mut c_void) {
    if let Some(cp) = prop_of(p) {
        frame_rate_fps_ranges_clear(&cp.handle);
    }
}

/// `EXPORT void obs_property_frame_rate_clear(obs_property_t *p)`
///
/// # Safety
/// As [`obs_property_frame_rate_fps_range_add`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_frame_rate_clear(p: *mut c_void) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    frame_rate_clear(&cp.handle);
    // C frees every option (S-015 §3.3).
    clear_options(cp);
}

/// `EXPORT enum obs_group_type obs_property_group_type(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-GROUP → INVALID, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_group_type(p: *mut c_void) -> u32 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::GROUP)
        .map(|cp| group_type(&cp.handle).as_raw())
        .unwrap_or(0) // OBS_GROUP_INVALID
}

/// `EXPORT obs_properties_t *obs_property_group_content(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-GROUP → NULL, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_group_content(p: *mut c_void) -> *mut c_void {
    let Some(cp) = prop_of(p) else {
        return std::ptr::null_mut();
    };
    if property_get_type(&cp.handle) != PropType::GROUP {
        return std::ptr::null_mut();
    }
    group_content(&cp.handle)
        .map(|g| g.as_ptr() as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

/// `EXPORT void obs_property_button_set_type(obs_property_t *p, enum obs_button_type type)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-BUTTON is a no-op, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_button_set_type(p: *mut c_void, ty: u32) {
    if let Some(cp) = prop_of(p) {
        property_button_set_type(&cp.handle, ButtonType::from_raw(ty));
    }
}

/// `EXPORT enum obs_button_type obs_property_button_type(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-BUTTON → DEFAULT, C behaviour).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_button_type(p: *mut c_void) -> u32 {
    prop_of(p)
        .filter(|cp| property_get_type(&cp.handle) == PropType::BUTTON)
        .map(|cp| property_button_type(&cp.handle).as_raw())
        .unwrap_or(0)
}

/// `EXPORT void obs_property_button_set_url(obs_property_t *p, char *url)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-BUTTON is a no-op, C
/// behaviour); `url` NULL or NUL-terminated (C's NULL `url` is UB — the
/// port stores NULL).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_button_set_url(p: *mut c_void, url: *mut c_char) {
    let Some(cp) = prop_of_mut(p) else {
        return;
    };
    property_button_set_url(&cp.handle, cstr(url).as_deref());
    if property_get_type(&cp.handle) != PropType::BUTTON {
        return; // C `get_button_data` — a non-BUTTON is a no-op (slot untouched)
    }
    // SAFETY: refresh the C copy (a button's URL, or NULL for none).
    let new = unsafe { store(property_button_url(&cp.handle).as_deref()) };
    // SAFETY: `cp.url` is a bridge-allocated duplicate (or NULL — `bfree` of NULL is a no-op); freed exactly once.
    unsafe { bfree(cp.url) };
    cp.url = new;
}

/// `EXPORT const char *obs_property_button_url(obs_property_t *p)`
///
/// # Safety
/// `p` NULL or a live property (NULL / a non-BUTTON → `""`, C behaviour;
/// a BUTTON without a URL → NULL, C).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn obs_property_button_url(p: *mut c_void) -> *const c_char {
    const EMPTY: *const c_char = c"".as_ptr();
    let Some(cp) = prop_of(p) else {
        return EMPTY;
    };
    if property_get_type(&cp.handle) != PropType::BUTTON {
        return EMPTY;
    }
    cp.url as *const c_char
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A C `obs_context_data`-shaped test object: a 64-byte buffer whose
    /// `data` field (byte 16) holds a token.
    struct FakeContext([u8; 64]);
    impl FakeContext {
        fn new(data: *mut c_void) -> Self {
            // SAFETY: test — writes only the `data` field of the C context struct (offset 16); the C struct has no fields before it.
            unsafe {
                let mut b = [0u8; 64];
                // SAFETY: the 16..24 range of a zeroed 64-byte buffer, written once before any read.
                (b.as_mut_ptr().add(16) as *mut *mut c_void).write_volatile(data);
                FakeContext(b)
            }
        }
    }

    // The tests share the module-global logs below AND the bridge's
    // pointer registries (CONT_MAP/PROP_MAP) — every test takes this lock
    // (the P1-06 CI fix: unfenced, the callback tests cleared and read the
    // shared MOD_LOG concurrently — the rustc-1.100.1 instrumented run
    // caught `v2_runs_after_v1_cleared_with_null` seeing 4 entries instead
    // of 2; the nextest job's process isolation hid it). The
    // `LOG_HANDLER_LOCK` fence of the R09-warning emitter stays on top
    // (that one also guards the crate-wide log-capture windows).
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    static MOD_LOG: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(vec![]);
    static CLICK_LOG: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(vec![]);
    static DESTROY_LOG: Mutex<Vec<usize>> = Mutex::new(vec![]);

    unsafe extern "C" fn rec_modified(
        props: *mut c_void,
        prop: *mut c_void,
        settings: *mut c_void,
    ) -> bool {
        MOD_LOG
            .lock()
            .unwrap()
            .push((props as usize, prop as usize, settings as usize));
        true
    }
    unsafe extern "C" fn rec_modified2(
        priv_: *mut c_void,
        props: *mut c_void,
        prop: *mut c_void,
        _settings: *mut c_void,
    ) -> bool {
        MOD_LOG
            .lock()
            .unwrap()
            .push((priv_ as usize, props as usize, prop as usize));
        true
    }
    unsafe extern "C" fn rec_click(
        props: *mut c_void,
        prop: *mut c_void,
        data: *mut c_void,
    ) -> bool {
        CLICK_LOG
            .lock()
            .unwrap()
            .push((props as usize, prop as usize, data as usize));
        true
    }
    unsafe extern "C" fn rec_destroy(param: *mut c_void) {
        DESTROY_LOG.lock().unwrap().push(param as usize);
    }

    fn s(b: &str) -> *mut c_char {
        // SAFETY: test — `bstrdup_bytes` returns a live NUL-terminated C string (the NUL is in the length).

        unsafe {
            // SAFETY: a C copy of a test string, leaked on purpose (test process).
            bstrdup_bytes(b.as_bytes())
        }
    }

    #[test]
    fn lifecycle_identity_and_strings() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: test — every call below is guarded by its own `# Safety` contract; handles stay alive in locals until their `obs_properties_destroy`.
        unsafe {
            let c = obs_properties_create();
            assert!(!c.is_null());
            let a = obs_properties_add_bool(c, s("a").cast_const(), s("A").cast_const());
            assert!(!a.is_null());
            // Iteration and lookup return the same C pointer.
            let first = obs_properties_first(c);
            assert_eq!(first, a);
            assert_eq!(obs_properties_get(c, s("a").cast_const()), a);
            // NULL container/property → C defaults.
            assert!(obs_properties_first(std::ptr::null_mut()).is_null());
            assert!(obs_properties_get(std::ptr::null_mut(), s("a").cast_const()).is_null());
            assert_eq!(
                obs_property_name(std::ptr::null_mut()),
                std::ptr::null_mut()
            );
            assert_eq!(obs_property_get_type(std::ptr::null_mut()), 0);
            assert!(!obs_property_button_url(std::ptr::null_mut()).is_null()); // C: ""
            // The name pointer is stable across calls.
            let n1 = obs_property_name(a);
            assert_eq!(n1, obs_property_name(a));
            let n = std::ffi::CStr::from_ptr(n1).to_str().unwrap();
            assert_eq!(n, "a");
            // Description refresh on set.
            let d1 = obs_property_description(a);
            assert_eq!(std::ffi::CStr::from_ptr(d1).to_str().unwrap(), "A");
            obs_property_set_description(a, s("A2").cast_const());
            let d2 = obs_property_description(a);
            assert_eq!(std::ffi::CStr::from_ptr(d2).to_str().unwrap(), "A2");
            // next(): next must return the exact pointer the add returned
            // (P1-27.6: iteration hands out the same identity every other
            // entry point uses); after the last → NULL, false.
            let b = obs_properties_add_int(c, s("b").cast_const(), s("B").cast_const(), 0, 10, 1);
            assert!(!b.is_null());
            let mut cur = a;
            assert!(obs_property_next(&mut cur));
            assert_eq!(cur, b);
            assert!(!obs_property_next(&mut cur));
            assert!(cur.is_null());
            obs_properties_destroy(c);
        }
    }

    #[test]
    fn duplicate_add_refused_with_log() {
        // The refused add logs the R09 warning through the process-global
        // handler — fence it against the log-capture tests' handler windows
        // (the crate-wide fence pattern; P1-06 CI fix round: an unfenced
        // emitter can land its line in a capture test's buffer).
        let _lock = crate::LOG_HANDLER_LOCK.lock().unwrap();
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: test — every call below is guarded by its own `# Safety` contract; handles stay alive in locals until their `obs_properties_destroy`.
        unsafe {
            let c = obs_properties_create();
            let a = obs_properties_add_bool(c, s("a").cast_const(), std::ptr::null_mut());
            assert!(!a.is_null());
            // A second add of the same name is refused (NULL).
            let dup = obs_properties_add_bool(c, s("a").cast_const(), std::ptr::null_mut());
            assert!(dup.is_null());
            // An editable non-STRING list is refused (R27), after the R09 check.
            let bad = obs_properties_add_list(
                c,
                s("e").cast_const(),
                std::ptr::null_mut(),
                1, // OBS_COMBO_TYPE_EDITABLE
                0, // OBS_COMBO_FORMAT_INT
            );
            assert!(bad.is_null());
            obs_properties_destroy(c);
        }
    }

    #[test]
    fn group_parent_and_content_pointers() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: test — every call below is guarded by its own `# Safety` contract; handles stay alive in locals until their `obs_properties_destroy`.
        unsafe {
            let top = obs_properties_create();
            let g1 = obs_properties_create();
            obs_properties_add_bool(g1, s("a").cast_const(), std::ptr::null_mut());
            let gp =
                obs_properties_add_group(top, s("g").cast_const(), std::ptr::null_mut(), 0, g1);
            assert!(!gp.is_null());
            // The content container is exactly the pointer it was created with.
            assert_eq!(obs_property_group_content(gp), g1);
            assert_eq!(obs_properties_get_parent(g1), top);
            // A top container has no parent.
            assert!(obs_properties_get_parent(top).is_null());
            obs_properties_destroy(top);
        }
    }

    // The param tokens are fake identity pointers (recorded, never
    // dereferenced) — distinct values, so no `dangling` (one per type).
    #[allow(clippy::manual_dangling_ptr)]
    #[test]
    fn destroy_order_param_callbacks() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: test — every call below is guarded by its own `# Safety` contract; handles stay alive in locals until their `obs_properties_destroy`.
        unsafe {
            // The vector-02 scenario: the top param callback first, then the
            // properties in insertion order (a nested group's content with its
            // own param last).
            DESTROY_LOG.lock().unwrap().clear();
            let tok_top = 1usize as *mut c_void;
            let tok_g1 = 2usize as *mut c_void;
            let tok_nested = 3usize as *mut c_void;
            let tok_g2 = 4usize as *mut c_void;
            let top = obs_properties_create_param(tok_top, Some(rec_destroy));
            let g1 = obs_properties_create_param(tok_g1, Some(rec_destroy));
            let nested = obs_properties_create_param(tok_nested, Some(rec_destroy));
            obs_properties_add_bool(nested, s("n").cast_const(), std::ptr::null_mut());
            let g2 = obs_properties_create_param(tok_g2, Some(rec_destroy));
            obs_properties_add_bool(g2, s("m").cast_const(), std::ptr::null_mut());
            let ngrp = obs_properties_add_group(
                g1,
                s("nested").cast_const(),
                std::ptr::null_mut(),
                0,
                nested,
            );
            assert!(!ngrp.is_null());
            let g1p =
                obs_properties_add_group(top, s("g1").cast_const(), std::ptr::null_mut(), 0, g1);
            assert!(!g1p.is_null());
            let g2p =
                obs_properties_add_group(top, s("g2").cast_const(), std::ptr::null_mut(), 0, g2);
            assert!(!g2p.is_null());
            obs_properties_add_bool(nested, s("z").cast_const(), std::ptr::null_mut());
            obs_properties_destroy(top);
            assert_eq!(*DESTROY_LOG.lock().unwrap(), vec![1, 2, 3, 4]);
        }
    }

    #[test]
    fn remove_group_destroys_content() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: test — every call below is guarded by its own `# Safety` contract; handles stay alive in locals until their `obs_properties_destroy`.
        unsafe {
            DESTROY_LOG.lock().unwrap().clear();
            let tok = 7usize as *mut c_void;
            let top = obs_properties_create();
            let g = obs_properties_create_param(tok, Some(rec_destroy));
            obs_properties_add_bool(g, s("a").cast_const(), std::ptr::null_mut());
            let gp = obs_properties_add_group(top, s("g").cast_const(), std::ptr::null_mut(), 0, g);
            assert!(!gp.is_null());
            obs_properties_remove_by_name(top, s("g").cast_const());
            // The content's param callback ran; the content pointer is dead
            // (the bridge no longer resolves it — no crash, C defaults).
            assert_eq!(*DESTROY_LOG.lock().unwrap(), vec![7]);
            assert_eq!(obs_properties_get_flags(g), 0);
            obs_properties_destroy(top);
        }
    }

    #[test]
    fn modified_callbacks_v1_v2_and_apply() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: test — every call below is guarded by its own `# Safety` contract; handles stay alive in locals until their `obs_properties_destroy`.
        unsafe {
            MOD_LOG.lock().unwrap().clear();
            let top = obs_properties_create();
            let g = obs_properties_create();
            let gp = obs_properties_add_group(top, s("g").cast_const(), std::ptr::null_mut(), 0, g);
            let a = obs_properties_add_bool(g, s("a").cast_const(), std::ptr::null_mut());
            let b = obs_properties_add_bool(g, s("b").cast_const(), std::ptr::null_mut());
            let settings = 0xC0DEusize as *mut c_void;
            obs_property_set_modified_callback(a, Some(rec_modified));
            // v1 beats v2 (S-015 Q-5).
            obs_property_set_modified_callback(b, Some(rec_modified));

            obs_property_set_modified_callback2(b, Some(rec_modified2), std::ptr::null_mut());
            let r = obs_property_modified(a, settings);
            assert!(r);
            let r = obs_property_modified(b, settings);
            assert!(r);
            let log = MOD_LOG.lock().unwrap().clone();
            // obs_property_modified passes the TOP-MOST container (S-015 §1).
            assert_eq!(log[0].0, top as usize);
            assert_eq!(log[0].1, a as usize);
            assert_eq!(log[0].2, settings as usize);
            assert_eq!(log[1].0, top as usize);
            assert_eq!(log[1].1, b as usize);
            // apply_settings passes the APPLIED container and runs the
            // collected callbacks in reverse collection order.
            MOD_LOG.lock().unwrap().clear();
            obs_properties_apply_settings(g, settings);
            let log = MOD_LOG.lock().unwrap().clone();
            assert_eq!(log.len(), 2);
            assert_eq!(log[0].0, g as usize); // b first (reverse of a, b)
            assert_eq!(log[0].1, b as usize);
            assert_eq!(log[0].2, settings as usize);
            assert_eq!(log[1].0, g as usize);
            assert_eq!(log[1].1, a as usize);
            assert_eq!(log[1].2, settings as usize);
            // A button click passes the context `data` (no priv).
            CLICK_LOG.lock().unwrap().clear();
            let btn =
                obs_properties_add_button(top, s("btn").cast_const(), s("Go"), Some(rec_click));
            assert!(!btn.is_null());
            let data_tok = 0xBEEFusize as *mut c_void;
            let ctx = FakeContext::new(data_tok);
            let r = obs_property_button_clicked(btn, &ctx.0 as *const _ as *mut c_void);
            assert!(r);
            let log = CLICK_LOG.lock().unwrap().clone();
            assert_eq!(log[0].0, top as usize); // top-most container (C `get_props`)
            assert_eq!(log[0].1, btn as usize);
            assert_eq!(log[0].2, data_tok as usize);
            // A NULL context → NULL data.
            let r = obs_property_button_clicked(btn, std::ptr::null_mut());
            assert!(r);
            let log = CLICK_LOG.lock().unwrap().clone();
            assert_eq!(log[1].2, 0);
            // A property with a modified callback fires it even with a
            // NULL settings pointer (rec_modified returns true).
            assert!(!obs_property_button_clicked(a, std::ptr::null_mut()));
            assert!(obs_property_modified(a, std::ptr::null_mut()));
            // `gp` keeps the group alive for the assertions above.
            let _ = gp;
            obs_properties_destroy(top);
        }
    }

    #[test]
    fn v2_runs_after_v1_cleared_with_null() {
        let _l = TEST_LOCK.lock().unwrap();
        // SAFETY: test — every call below is guarded by its own `# Safety` contract; handles stay alive in locals until their `obs_properties_destroy`.
        unsafe {
            // Regression (P1-27.6, toolchain finding F-2): on rustc 1.99.1 a
            // NULL passed into an exported `extern "C" fn` fn-pointer parameter
            // is an "invalid value" — a null check on the bare pointer gets
            // miscompiled away (the trampoline stayed set and suppressed v2 in
            // the release staticlib). The `Option` parameter type makes `None`
            // a valid value; this sequence must clear v1 so v2 runs.
            MOD_LOG.lock().unwrap().clear();
            let c = obs_properties_create();
            let p = obs_properties_add_bool(c, s("p").cast_const(), std::ptr::null_mut());
            let settings = 0xC0DEusize as *mut c_void;
            obs_property_set_modified_callback(p, Some(rec_modified));
            assert!(obs_property_modified(p, settings));
            // Clear v1 with a C NULL, then v2 must run.
            obs_property_set_modified_callback(p, None);

            obs_property_set_modified_callback2(p, Some(rec_modified2), std::ptr::null_mut());
            assert!(obs_property_modified(p, settings));
            let log = MOD_LOG.lock().unwrap().clone();
            assert_eq!(log.len(), 2);
            // log[0]: the v1 call (props, prop, settings); log[1]: the v2 call
            // (priv, props, prop) — v2 ran after the NULL clear of v1.
            assert_eq!(log[0].1, p as usize);
            assert_eq!(log[1].2, p as usize);
            obs_properties_destroy(c);
        }
    }

    #[test]
    fn mutation_keeps_untouched_string_allocations() {
        let _l = TEST_LOCK.lock().unwrap();
        // Regression (P1-27.6 bug review round 1): a list/option mutation
        // used to drain and re-store every stored C string, so the
        // `const char *` of an untouched item dangled after an unrelated
        // add (C keeps the same allocation — S-015 §3.3: a string stays
        // valid until THAT SAME attribute is changed, removed, or the
        // property is destroyed). Address equality is the sharp assertion
        // (contents alone cannot catch a reused allocation); run in
        // release too (the F-2 pattern — the old bug needed release).
        // SAFETY: test — every call below is guarded by its own `# Safety` contract; handles stay alive in locals until their `obs_properties_destroy`.
        unsafe {
            let c = obs_properties_create();
            // A LIST of STRING format (OBS_COMBO_TYPE_LIST=2,
            // OBS_COMBO_FORMAT_STRING=3).
            let l = obs_properties_add_list(c, s("l").cast_const(), std::ptr::null_mut(), 2, 3);
            assert!(!l.is_null());
            obs_property_list_add_string(l, s("first").cast_const(), s("1").cast_const());
            let n0 = obs_property_list_item_name(l, 0);
            let v0 = obs_property_list_item_string(l, 0);
            assert!(!n0.is_null() && !v0.is_null());
            // add: the untouched item 0 keeps its name + value allocations.
            obs_property_list_add_string(l, s("second").cast_const(), s("2").cast_const());
            let n2 = obs_property_list_item_name(l, 1);
            assert_eq!(obs_property_list_item_name(l, 0), n0);
            assert_eq!(obs_property_list_item_string(l, 0), v0);
            assert_eq!(cstr(n0).as_deref(), Some("first"));
            assert_eq!(cstr(v0).as_deref(), Some("1"));
            // insert at 0: "first" moves to 1, "second" to 2 — same
            // allocations.
            obs_property_list_insert_string(l, 0, s("zero").cast_const(), s("0").cast_const());
            let nz = obs_property_list_item_name(l, 0);
            assert_eq!(obs_property_list_item_name(l, 1), n0);
            assert_eq!(obs_property_list_item_string(l, 1), v0);
            assert_eq!(obs_property_list_item_name(l, 2), n2);
            assert_eq!(cstr(n0).as_deref(), Some("first"));
            // remove item 1: item 0's allocation is untouched.
            obs_property_list_item_remove(l, 1);
            assert_eq!(obs_property_list_item_name(l, 0), nz);
            assert_eq!(cstr(nz).as_deref(), Some("zero"));

            // FRAME_RATE options: name + description across add/insert.
            let f = obs_properties_add_frame_rate(c, s("f").cast_const(), std::ptr::null_mut());
            assert!(!f.is_null());
            obs_property_frame_rate_option_add(f, s("a").cast_const(), s("da").cast_const());
            let on0 = obs_property_frame_rate_option_name(f, 0);
            let od0 = obs_property_frame_rate_option_description(f, 0);
            assert!(!on0.is_null() && !od0.is_null());
            // add: the untouched option 0 keeps its allocations.
            obs_property_frame_rate_option_add(f, s("b").cast_const(), s("db").cast_const());
            assert_eq!(obs_property_frame_rate_option_name(f, 0), on0);
            assert_eq!(obs_property_frame_rate_option_description(f, 0), od0);
            assert_eq!(cstr(on0).as_deref(), Some("a"));
            assert_eq!(cstr(od0).as_deref(), Some("da"));
            // insert at 0: option "a" moves to 1 — same allocations.
            obs_property_frame_rate_option_insert(f, 0, s("z").cast_const(), s("dz").cast_const());
            assert_eq!(obs_property_frame_rate_option_name(f, 1), on0);
            assert_eq!(obs_property_frame_rate_option_description(f, 1), od0);
            assert_eq!(cstr(on0).as_deref(), Some("a"));

            obs_properties_destroy(c);
        }
    }
}
