//! Port of `pulseaudio-wrapper.c` / `.h` (S-055 §7.1): the reference-counted
//! threaded-mainloop + context wrapper and the blocking query helpers.
//!
//! C keeps a process-wide `refs` counter, mainloop and context; every query
//! helper waits for a good context, then runs its operation under the
//! mainloop lock until it completes. The port keeps the same shape:
//!
//! - [`init`] / [`unref`] mirror `pulseaudio_init` / `pulseaudio_unref`
//!   (S-055 R32): the first `init` creates and starts the mainloop and a
//!   context named `OBS-Monitor` with the `application.name=OBS`,
//!   `application.icon_name=obs`, `media.role=production` properties, a state
//!   callback (signals the mainloop) and a `NOAUTOSPAWN` connect to the
//!   default server; `unref` tears everything down when the counter hits 0.
//!   **D-2 fix:** the C failure path of `audio_monitor_create` calls `unref`
//!   without a matching `init`, wrapping the unsigned counter — the port's
//!   monitor only unrefs what it initialized (see `output`), so the counter
//!   never underflows and the wrapper keeps working after a failed create.
//! - The query helpers ([`get_server_info`], [`get_sink_info_list`],
//!   [`get_sink_info`]) mirror S-055 R33: wait for a good context (false
//!   otherwise), start the operation under the mainloop lock, wait until it
//!   is no longer running. A by-name query for an unknown name calls the
//!   callback with `eol < 0` (the server's behaviour, S-055 R33).
//! - [`get_default_id`] / [`devices_match`] mirror S-055 R34 (the `"default"`
//!   pseudo-id resolves through the server's default sink; `devices_match`
//!   appends `.monitor` to the output side — Q-5).
//!
//! The C wrapper's source-info helpers (`pulseaudio_get_source_info_list` /
//! `..._by_name`), `pulseaudio_set_underflow_callback` and
//! `pulseaudio_accept` are **not** ported: nothing in the monitoring backend
//! calls them (the enum uses the sink list, the monitor uses the server +
//! sink-by-name queries; the underflow callback is never set; `accept`
//! pairs with a `signal(1)` the backend never issues) — dead surface in this
//! crate's universe.

use std::ffi::{CStr, CString};
use std::os::raw::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, Ordering};

use crate::ffi;

/// C's reference counter (`pulseaudio_refs`), guarded by `pulseaudio_mutex`.
/// The mainloop/context handles live in separate atomics: C reads those
/// globals **unguarded** (the init/unref discipline at the monitor lifecycle
/// boundaries makes the short reads safe), and a locked read would deadlock —
/// `init` holds this mutex across the connect whose synchronous state
/// callback signals the mainloop.
struct WrapperState {
    /// C `pulseaudio_refs` (unsigned; the D-2 fix keeps it from underflowing).
    refs: u32,
}

static WRAPPER: Mutex<WrapperState> = Mutex::new(WrapperState { refs: 0 });

/// C `pulseaudio_mainloop` — written under `WRAPPER`, read lock-free.
static MAINLOOP: AtomicPtr<ffi::PaThreadedMainloop> = AtomicPtr::new(std::ptr::null_mut());
/// C `pulseaudio_context` — written under `WRAPPER`, read lock-free.
static CONTEXT: AtomicPtr<ffi::PaContext> = AtomicPtr::new(std::ptr::null_mut());

fn wrapper() -> std::sync::MutexGuard<'static, WrapperState> {
    WRAPPER.lock().expect("wrapper mutex poisoned")
}

/// The current mainloop/context pointers (C reads the globals unguarded —
/// the init/unref discipline at the monitor lifecycle boundaries makes the
/// short read safe, as in C). Lock-free on purpose: the synchronous state
/// callback that `init`'s connect fires must be able to signal the mainloop
/// while `init` holds the `WRAPPER` lock.
fn pointers() -> (
    Option<NonNull<ffi::PaThreadedMainloop>>,
    Option<NonNull<ffi::PaContext>>,
) {
    (
        NonNull::new(MAINLOOP.load(Ordering::SeqCst)),
        NonNull::new(CONTEXT.load(Ordering::SeqCst)),
    )
}

/// SAFETY: `p` is a live proplist; `key`/`value` are NUL-free.
unsafe fn set(p: *mut ffi::PaProplist, key: &str, value: &str) {
    let (Ok(key), Ok(value)) = (CString::new(key), CString::new(value)) else {
        return; // unreachable: the literals contain no NUL
    };
    // SAFETY: `p`/`key`/`value` are live for the call.
    unsafe { ffi::pa_proplist_sets(p, key.as_ptr(), value.as_ptr()) };
}

/// C `pulseaudio_properties` — the OBS application properties.
fn properties() -> *mut ffi::PaProplist {
    // SAFETY: `pa_proplist_new` returns a fresh owned proplist.
    let p = unsafe { ffi::pa_proplist_new() };
    // SAFETY: `p` is the fresh proplist.
    unsafe {
        set(p, "application.name", "OBS");
        set(p, "application.icon_name", "obs");
        set(p, "media.role", "production");
    }
    p
}

/// C `pulseaudio_context_state_changed` — a no-op todo-reconnect stub that
/// only signals the mainloop (S-055 R32).
unsafe extern "C" fn context_state_changed(_c: *mut ffi::PaContext, _d: *mut c_void) {
    mainloop::signal(0);
}

/// C `pulseaudio_init_context` (under the mainloop lock): the properties, the
/// `OBS-Monitor` context, the state callback and the `NOAUTOSPAWN` connect.
fn init_context(mainloop: NonNull<ffi::PaThreadedMainloop>) -> NonNull<ffi::PaContext> {
    lock(mainloop);
    // SAFETY: `mainloop` is the live mainloop (wrapper-owned until unref-to-zero);
    // the api pointer is only handed back to `pa_context_new_with_proplist`.
    let api = unsafe { ffi::pa_threaded_mainloop_get_api(mainloop.as_ptr()) };
    let proplist = properties();
    let name = CString::new("OBS-Monitor").expect("static name");
    // SAFETY: `api`/`proplist`/`name` are live for the call; the context is
    // freshly allocated by libpulse.
    let context = unsafe { ffi::pa_context_new_with_proplist(api, name.as_ptr(), proplist) };
    // SAFETY: `context` is the fresh context; the callback is a valid fn item.
    unsafe {
        ffi::pa_context_set_state_callback(
            context,
            Some(context_state_changed),
            std::ptr::null_mut(),
        )
    };
    // SAFETY: `context` is live; NULL server = the default server; the flags
    // and spawn API are as in C.
    unsafe {
        ffi::pa_context_connect(
            context,
            std::ptr::null(),
            ffi::PA_CONTEXT_NOAUTOSPAWN,
            std::ptr::null(),
        )
    };
    // SAFETY: `proplist` is the owned proplist from `properties`.
    unsafe { ffi::pa_proplist_free(proplist) };
    unlock(mainloop);
    // A NULL context here means libpulse ran out of memory — the C reference
    // crashes on it too (the state callback / connect would deref NULL); the
    // port keeps the same assumption, documented.
    NonNull::new(context).expect("pa_context_new_with_proplist returned NULL (OOM)")
}

/// C `pulseaudio_init` (S-055 R32): create + start the mainloop and the
/// context on the first reference, then count. Always succeeds (C returns 0;
/// the port drops the unused return).
pub fn init() {
    let mut w = wrapper();
    if w.refs == 0 {
        // SAFETY: `pa_threaded_mainloop_new` returns a fresh owned mainloop.
        let mainloop = unsafe { ffi::pa_threaded_mainloop_new() };
        // SAFETY: `mainloop` is the fresh mainloop; start only fails on a dead
        // thread (as in C, the return is ignored).
        unsafe { ffi::pa_threaded_mainloop_start(mainloop) };
        let mainloop =
            NonNull::new(mainloop).expect("pa_threaded_mainloop_new returned NULL (OOM)");
        // C stores pulseaudio_mainloop before init_context — the connect's
        // synchronous state callback signals it (the lock-free read sees it).
        MAINLOOP.store(mainloop.as_ptr(), Ordering::SeqCst);
        let context = init_context(mainloop);
        CONTEXT.store(context.as_ptr(), Ordering::SeqCst);
    }
    w.refs = w.refs.wrapping_add(1);
}

/// C `pulseaudio_unref` (S-055 R32): decrement; at zero disconnect + free the
/// context and stop + free the mainloop. The port never underflows in correct
/// use (D-2 fix — callers only unref what they initialized; the debug assert
/// pins the discipline).
pub fn unref() {
    let mut w = wrapper();
    debug_assert!(w.refs > 0, "unref without a matching init (D-2)");
    w.refs -= 1;
    if w.refs == 0 {
        // C reads the globals unguarded; swap-to-null claims them (this is the
        // only writer at refs == 0, under the mutex).
        let mainloop = MAINLOOP.swap(std::ptr::null_mut(), Ordering::SeqCst);
        if let Some(mainloop) = NonNull::new(mainloop) {
            let context = CONTEXT.swap(std::ptr::null_mut(), Ordering::SeqCst);
            if let Some(context) = NonNull::new(context) {
                lock(mainloop);
                // SAFETY: `context` is the live context (wrapper-owned).
                unsafe { ffi::pa_context_disconnect(context.as_ptr()) };
                // SAFETY: `context` is live; unref drops the last reference.
                unsafe { ffi::pa_context_unref(context.as_ptr()) };
                unlock(mainloop);
            }
            // SAFETY: `mainloop` is the live mainloop (wrapper-owned); stop +
            // free in C's order.
            unsafe {
                ffi::pa_threaded_mainloop_stop(mainloop.as_ptr());
                ffi::pa_threaded_mainloop_free(mainloop.as_ptr());
            }
        }
    }
}

/// C `pulseaudio_lock` (the mainloop lock). NULL mainloop: the C reference
/// crashes (real libpulse) / the harness counts the call; the port no-ops —
/// unreachable after the D-2 fix (see the module docs).
pub fn lock(mainloop: NonNull<ffi::PaThreadedMainloop>) {
    // SAFETY: `mainloop` is the live mainloop (wrapper-owned until unref-to-zero).
    unsafe { ffi::pa_threaded_mainloop_lock(mainloop.as_ptr()) };
}

/// C `pulseaudio_unlock`.
pub fn unlock(mainloop: NonNull<ffi::PaThreadedMainloop>) {
    // SAFETY: `mainloop` is the live mainloop (wrapper-owned).
    unsafe { ffi::pa_threaded_mainloop_unlock(mainloop.as_ptr()) };
}

/// C `pulseaudio_wait` — wait for events on the mainloop.
pub fn wait(mainloop: NonNull<ffi::PaThreadedMainloop>) {
    // SAFETY: `mainloop` is the live mainloop (wrapper-owned).
    unsafe { ffi::pa_threaded_mainloop_wait(mainloop.as_ptr()) };
}

/// C `pulseaudio_signal` (S-055 R33: the callbacks signal the waiting query).
pub fn signal(mainloop: NonNull<ffi::PaThreadedMainloop>, wait_for_accept: i32) {
    // SAFETY: `mainloop` is the live mainloop (wrapper-owned).
    unsafe { ffi::pa_threaded_mainloop_signal(mainloop.as_ptr(), wait_for_accept) };
}

/// The argument-less mainloop helpers the C callbacks and `output.rs` use
/// (C's `pulseaudio_lock`/`unlock`/`wait`/`signal` read the globals; the port
/// reads the current pointer — no-op when unset, see [`lock`]).
pub mod mainloop {
    use super::pointers;

    /// C `pulseaudio_lock()`.
    pub fn lock() {
        if let (Some(mainloop), _) = pointers() {
            super::lock(mainloop);
        }
    }

    /// C `pulseaudio_unlock()`.
    pub fn unlock() {
        if let (Some(mainloop), _) = pointers() {
            super::unlock(mainloop);
        }
    }

    // C `pulseaudio_wait()` — the argument-less read of the current mainloop;
    // `context_ready` uses the pointer-holding `super::wait` directly, so no
    // caller needs this form — dropped (dead surface).

    /// C `pulseaudio_signal(wait_for_accept)`.
    pub fn signal(wait_for_accept: i32) {
        if let (Some(mainloop), _) = pointers() {
            super::signal(mainloop, wait_for_accept);
        }
    }
}

/// C `pulseaudio_context_ready` (S-055 R33): false when the context is not
/// good (failed/terminated); otherwise wait until it is ready.
fn context_ready() -> bool {
    let (Some(mainloop), Some(context)) = pointers() else {
        return false;
    };
    lock(mainloop);
    // SAFETY: `context` is the live context (wrapper-owned).
    let good = ffi::context_is_good(unsafe { ffi::pa_context_get_state(context.as_ptr()) });
    if good {
        // SAFETY: `context` is the live context.
        while unsafe { ffi::pa_context_get_state(context.as_ptr()) } != ffi::PA_CONTEXT_READY {
            wait(mainloop);
        }
    }
    unlock(mainloop);
    good
}

/// Run one blocking introspect query (S-055 R33): context-ready check, then
/// the operation under the mainloop lock until it is no longer running.
fn query(
    start: impl FnOnce(*mut ffi::PaContext, *mut c_void) -> *mut ffi::PaOperation,
    ud: *mut c_void,
) -> bool {
    if !context_ready() {
        return false;
    }
    let (Some(mainloop), Some(context)) = pointers() else {
        return false;
    };
    lock(mainloop);
    let operation = start(context.as_ptr(), ud);
    if operation.is_null() {
        unlock(mainloop);
        return false;
    }
    // SAFETY: `operation` is the live operation.
    while unsafe { ffi::pa_operation_get_state(operation) } == ffi::PA_OPERATION_RUNNING {
        wait(mainloop);
    }
    // SAFETY: `operation` is live; unref drops the last reference (C's
    // `pa_operation_unref`).
    unsafe { ffi::pa_operation_unref(operation) };
    unlock(mainloop);
    true
}

/// C `pulseaudio_get_server_info`.
pub fn get_server_info(cb: ffi::PaServerInfoCb, ud: *mut c_void) -> bool {
    query(
        |c, ud| {
            // SAFETY: `c` is the wrapper's live context (query holds it under
            // the mainloop lock); `cb`/`ud` are the caller's callback/userdata.
            unsafe { ffi::pa_context_get_server_info(c, cb, ud) }
        },
        ud,
    )
}

/// C `pulseaudio_get_sink_info_list`.
pub fn get_sink_info_list(cb: ffi::PaSinkInfoCb, ud: *mut c_void) -> bool {
    query(
        |c, ud| {
            // SAFETY: `c` is the wrapper's live context (query holds it under
            // the mainloop lock); `cb`/`ud` are the caller's callback/userdata.
            unsafe { ffi::pa_context_get_sink_info_list(c, cb, ud) }
        },
        ud,
    )
}

/// C `pulseaudio_get_sink_info` — a by-name query; an unknown name calls the
/// callback with `eol < 0` (S-055 R33).
pub fn get_sink_info(cb: ffi::PaSinkInfoCb, name: &str, ud: *mut c_void) -> bool {
    // C passes the name through; a name with an interior NUL would truncate
    // (C's `strlen` semantics) — sink/device names are NUL-free.
    let Ok(name) = CString::new(name) else {
        return false;
    };
    query(
        move |c, ud| {
            // SAFETY: `c` is the wrapper's live context (query holds it under
            // the mainloop lock); `name`/`cb`/`ud` are live for the call.
            unsafe { ffi::pa_context_get_sink_info_by_name(c, name.as_ptr(), cb, ud) }
        },
        ud,
    )
}

/// C `pulseaudio_stream_new` — a new playback stream with the OBS properties
/// (S-055 R37 step 9: named after the source).
pub fn stream_new(
    name: &str,
    spec: &ffi::PaSampleSpec,
    map: &ffi::PaChannelMap,
) -> Option<NonNull<ffi::PaStream>> {
    if !context_ready() {
        return None;
    }
    let (Some(mainloop), Some(context)) = pointers() else {
        return None;
    };
    let Ok(name) = CString::new(name) else {
        return None;
    };
    lock(mainloop);
    let proplist = properties();
    // SAFETY: `context`/`name`/`spec`/`map`/`proplist` are live for the call;
    // the stream is freshly allocated by libpulse.
    let stream = unsafe {
        ffi::pa_stream_new_with_proplist(
            context.as_ptr(),
            name.as_ptr(),
            spec as *const ffi::PaSampleSpec,
            map as *const ffi::PaChannelMap,
            proplist,
        )
    };
    // SAFETY: `proplist` is the owned proplist from `properties`.
    unsafe { ffi::pa_proplist_free(proplist) };
    unlock(mainloop);
    NonNull::new(stream)
}

/// C `pulseaudio_connect_playback` (S-055 R37 step 9): connect the stream to
/// the device with the buffer attributes + flags. False on failure (C's
/// negative return). The C helper's defensive device-string copy is dropped
/// (the `CString` lives for the call — semantically identical).
pub fn connect_playback(
    stream: NonNull<ffi::PaStream>,
    device: &str,
    attr: &ffi::PaBufferAttr,
    flags: ffi::PaStreamFlags,
) -> bool {
    if !context_ready() {
        return false;
    }
    let (Some(mainloop), _) = pointers() else {
        return false;
    };
    let Ok(device) = CString::new(device) else {
        return false;
    };
    lock(mainloop);
    // SAFETY: `stream` is the live stream (monitor-owned); `device`/`attr`
    // are live for the call; NULL volume/sync as in C.
    let ret = unsafe {
        ffi::pa_stream_connect_playback(
            stream.as_ptr(),
            device.as_ptr(),
            attr as *const ffi::PaBufferAttr,
            flags,
            std::ptr::null(),
            std::ptr::null_mut(),
        )
    };
    unlock(mainloop);
    ret >= 0
}

/// C `pulseaudio_write_callback` — set (or, as the monitor uses it, clear)
/// the stream's write callback. The monitor only ever clears it (the writes
/// run synchronously from the playback callback, S-055 R41); the callback
/// setters wait for a good context and no-op otherwise (S-055 R33).
pub fn write_callback(stream: NonNull<ffi::PaStream>, cb: ffi::PaStreamRequestCb, ud: *mut c_void) {
    if !context_ready() {
        return;
    }
    let (Some(mainloop), _) = pointers() else {
        return;
    };
    lock(mainloop);
    // SAFETY: `stream` is the live stream (monitor-owned); `cb`/`ud` as given.
    unsafe { ffi::pa_stream_set_write_callback(stream.as_ptr(), cb, ud) };
    unlock(mainloop);
}

/// C `pulseaudio_default_output` — the `get_default_id` query state.
struct GetDefaultState {
    /// C `default_sink_name` (bstrdup'd; NULL stays NULL).
    name: Option<String>,
}

/// C `pulseaudio_default_devices` — the server-info callback of
/// [`get_default_id`].
unsafe extern "C" fn default_devices_cb(
    _c: *mut ffi::PaContext,
    i: *const ffi::PaServerInfo,
    ud: *mut c_void,
) {
    // SAFETY: `ud` is the `GetDefaultState` of the synchronous
    // [`get_default_id`] call.
    let state = unsafe { &mut *(ud.cast::<GetDefaultState>()) };
    // SAFETY: `i` is the server info libpulse just delivered (the query runs
    // synchronously inside the wrapper call).
    let info = unsafe { &*i };
    state.name = if info.default_sink_name.is_null() {
        None
    } else {
        // SAFETY: `default_sink_name` is a NUL-terminated C string (non-NULL in
        // this branch), owned by libpulse for the callback's duration.
        Some(
            unsafe { CStr::from_ptr(info.default_sink_name) }
                .to_string_lossy()
                .into_owned(),
        )
    };
    mainloop::signal(0);
}

/// C `get_default_id` (S-055 R34): init, one server-info query, unref; the
/// result is the default sink name — or the **empty string** when the name is
/// NULL or empty.
pub fn get_default_id() -> String {
    init();
    let mut state = GetDefaultState { name: None };
    // The C helper ignores the query result (a failed query leaves the name
    // NULL → the empty string); same here.
    get_server_info(
        Some(default_devices_cb),
        std::ptr::addr_of_mut!(state).cast(),
    );
    unref();
    match state.name {
        Some(name) if !name.is_empty() => name,
        _ => String::new(),
    }
}

/// C `devices_match` (S-055 R34, Q-5): does the capture device `id1` refer to
/// the same endpoint as the monitoring output `id2`? `"default"` on either
/// side resolves to `<default sink>.monitor` first; `id2` (the output side)
/// always gets `.monitor` appended. `None` (C's NULL) on either side never
/// matches — without touching the server.
pub fn devices_match(id1: Option<&str>, id2: Option<&str>) -> bool {
    let (Some(id1), Some(id2)) = (id1, id2) else {
        return false;
    };
    // C resolves the default sink at most once (name_default is cached).
    let mut name_default: Option<String> = None;
    let name1 = if id1 == "default" {
        let default = name_default.get_or_insert_with(get_default_id);
        format!("{default}.monitor")
    } else {
        id1.to_owned()
    };
    let name2 = if id2 == "default" {
        let default = name_default.get_or_insert_with(get_default_id);
        format!("{default}.monitor")
    } else {
        format!("{id2}.monitor")
    };
    name1 == name2
}
