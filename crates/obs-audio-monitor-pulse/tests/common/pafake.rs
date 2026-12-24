//! The fake PulseAudio server for the Rust tests — the same observable
//! semantics as the C conformance harness's `test/conformance/gen/utilrest_pafake.c`
//! (S-055 §10): a synchronous in-process model of the threaded mainloop,
//! context, operations and playback stream.
//!
//! # Mechanism (the link-time substitution, as in C)
//!
//! The crate's FFI declares the `pa_*` symbols; this module **defines** them
//! (`#[no_mangle] extern "C"`), so the test binary's definitions win over the
//! real libpulse for the server surface — exactly the C runner's mechanism
//! (the runner links the pafake instead of the real server calls). The pure
//! helpers (`pa_sample_spec_valid`, `pa_frame_size`, `pa_usec_to_bytes`,
//! `pa_sample_format_to_string`) and the proplist API are **not** defined
//! here — they come from the real libpulse, as in the C harness (so the
//! format names and the tlength arithmetic are the reference ones).
//!
//! # Why a Rust fake instead of linking the C pafake
//!
//! The C pafake is tied to the conformance runner's script language
//! (`utilrest_api.h`, the `ur_pa_log` sink the runner defines, the C struct
//! layouts of the runner) — linking it into a Rust test build would mean
//! compiling runner glue + a C `ur_pa_log` implementation (variadic — not
//! expressible in Rust) + mirroring `struct ur_pa_cfg` in Rust. The Rust fake
//! here is smaller and records **structured** events (full written bytes,
//! not the C harness's 24-byte hex prefix), which is what the byte-exact
//! sink-write assertions need. The C vectors stay the C oracle
//! (`run.sh check utilrest`); these tests mirror what they pin.
//!
//! # Fidelity notes
//!
//! - The mainloop lock/unlock/wait/signal are no-ops (the tests are
//!   single-threaded; the C pafake uses a recursive mutex for its threaded
//!   model — the ported call paths never nest the mainloop lock within one
//!   call chain, so the no-op is observationally identical). NULL-mainloop
//!   calls are counted ([`Stats::null_mainloop_calls`]) — the D-2 observable.
//! - [`PaEvent::Write`] records the **full** written bytes (the C pafake logs
//!   a 24-byte hex prefix + the length); the byte-exact assertions need the
//!   full data.
//! - The input planes are FLOAT_PLANAR bytes; the float↔byte conversion uses
//!   little-endian (the C reinterprets natively — LE on every supported
//!   target).

#![allow(dead_code)] // shared by the test binaries; not every test uses every helper

use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};

use obs_audio_monitor_pulse::{AudioInput, Level, SourceState, set_log_handler};
use obs_media_io::audio::get_audio_channels;
use obs_media_io::enums::{AudioFormat, MAX_AV_PLANES, ResampleInfo};
use obs_media_io::resampler::{ResampleOutcome, Resampler, ResamplerError};
use std::sync::{Mutex, MutexGuard};

// ------------------------------------------------------------- C struct mirrors
//
// The prefix mirrors of the libpulse introspect structs (the same layouts the
// crate's `ffi` module mirrors — pinned to the system headers, 17.0). The
// crate reads these through its own mirrors; a layout divergence on either
// side fails the tests (the mutual check).

#[repr(C)]
struct FakeSampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct FakeChannelMap {
    channels: u8,
    map: [c_int; 32],
}

#[repr(C)]
struct FakeBufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

#[repr(C)]
struct FakeSinkInfo {
    name: *const c_char,
    index: u32,
    description: *const c_char,
    sample_spec: FakeSampleSpec,
}

#[repr(C)]
struct FakeServerInfo {
    user_name: *const c_char,
    host_name: *const c_char,
    server_version: *const c_char,
    server_name: *const c_char,
    sample_spec: FakeSampleSpec,
    default_sink_name: *const c_char,
}

// The opaque handle types (the crate's pointers). The mainloop/api/operation
// carry no inspectable state; context + stream are the boxed state holders
// (the fake never inspects the crate's view of them).
struct FakeMainloopApi;
struct FakeMainloop;
struct FakeOperation;

/// C `pa_context_t` — the fake's boxed context state.
struct FakeContext {
    state: c_int,
    cb: Option<unsafe extern "C" fn(*mut FakeContext, *mut c_void)>,
    cbdata: *mut c_void,
}

/// C `pa_stream_t` — the fake's boxed stream state.
pub struct FakeStream {
    #[allow(dead_code)]
    refs: c_int,
    corked: bool,
    #[allow(dead_code)]
    connected: bool,
    /// The registered write callback + userdata — the C
    /// `pa_stream_request_cb_t` shape: `(stream, nbytes, userdata)` (3
    /// params; stream.h). The monitor only ever clears it (`None`);
    /// [`fire_write_callback`] exercises the stored/fired shape.
    write_cb: Option<unsafe extern "C" fn(*mut FakeStream, usize, *mut c_void)>,
    write_cb_ud: *mut c_void,
}

// Context states (def.h) — the fake's own copies (the crate's ffi module is
// private; the values are the C constants).
const CTX_READY: c_int = 4;
const CTX_FAILED: c_int = 5;
const CTX_TERMINATED: c_int = 6;
const OP_DONE: c_int = 1;
const STREAM_START_CORKED: u32 = 0x1;

// ---------------------------------------------------------------- fake state

#[derive(Clone)]
pub struct Sink {
    pub name: String,
    pub desc: String,
    pub format: c_int,
    pub rate: u32,
    pub channels: u8,
}

#[derive(Default)]
pub struct Cfg {
    pub server_name: String,
    pub server_version: String,
    /// `None` = the C's `default_sink_null` (the server reports NULL).
    pub default_sink: Option<String>,
    pub sinks: Vec<Sink>,
    pub connect_fails: bool,
    pub ops_fail: bool,
    pub stream_new_fails: bool,
    pub connect_ret: c_int,
    /// Non-zero: `pa_stream_begin_write` reports this many bytes (the C's
    /// `begin_size`); 0 = accept the offered size.
    pub begin_size: usize,
    pub begin_ret: c_int,
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub loops_created: u32,
    pub loops_freed: u32,
    pub contexts_created: u32,
    pub contexts_freed: u32,
    /// `pa_threaded_mainloop_*` calls that hit a NULL mainloop (the C
    /// harness counts them; the D-2 fix keeps this at 0).
    pub null_mainloop_calls: u32,
}

/// One observed playback-stream event (the C harness's `pa ...` log lines,
/// structured).
#[derive(Debug, Clone)]
pub enum PaEvent {
    /// `pa_stream_new_with_proplist` — the spec + channel-map fields the C
    /// harness logs (via `pa_sample_spec_snprint` + map0/map3/map4).
    StreamNew {
        name: String,
        format: c_int,
        rate: u32,
        channels: u8,
        map_channels: u8,
        map0: c_int,
        map3: c_int,
        map4: c_int,
    },
    /// `pa_stream_connect_playback`.
    StreamConnect {
        dev: String,
        tlength: u32,
        fragsize: u32,
        maxlength: u32,
        minreq: u32,
        prebuf: u32,
        flags: u32,
    },
    /// `pa_stream_set_buffer_attr`.
    SetBufferAttr {
        tlength: u32,
        fragsize: u32,
        maxlength: u32,
        minreq: u32,
        prebuf: u32,
    },
    /// `pa_stream_cork` (true = cork, false = uncork).
    Cork { corked: bool },
    /// `pa_stream_begin_write` failed.
    BeginWriteFail,
    /// `pa_stream_cancel_write`.
    CancelWrite,
    /// `pa_stream_write` — the **full** written bytes (stronger than the C
    /// harness's 24-byte hex prefix).
    Write { bytes: usize, data: Vec<u8> },
    /// `pa_stream_set_write_callback` (false = cleared).
    WriteCallbackSet { set: bool },
    /// `pa_stream_disconnect`.
    Disconnect,
    /// `pa_stream_unref`.
    StreamUnref,
}

thread_local! {
    static CFG: RefCell<Cfg> = RefCell::new(Cfg::default());
    static STATS: RefCell<Stats> = RefCell::new(Stats::default());
    static EVENTS: RefCell<Vec<PaEvent>> = const { RefCell::new(Vec::new()) };
    /// The begin_write buffer (the C's `static uint8_t wbuf[1 << 16]`).
    static WBUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// The captured `blog` lines (level + the "pulse-am: ..." text).
    static LOGS: RefCell<Vec<(Level, String)>> = const { RefCell::new(Vec::new()) };
    static RESAMPLER_FAIL: RefCell<bool> = const { RefCell::new(false) };
    /// Per-`resample` failure (the C `audio_resampler_resample` returning
    /// `false` — distinct from [`RESAMPLER_FAIL`], the CREATE failure).
    static RESAMPLE_FAIL: RefCell<bool> = const { RefCell::new(false) };
    /// The most recent stream (the write-callback shape pin fires its stored
    /// callback — [`fire_write_callback`]).
    static LAST_STREAM: RefCell<Option<*mut FakeStream>> = const { RefCell::new(None) };
    /// The teardown probe hook (the lock-discipline test): fired inside
    /// `pa_stream_disconnect` — see [`set_disconnect_hook`].
    static DISCONNECT_HOOK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
    /// The reentrant-feed hook (the try-lock-busy test): fired inside
    /// `pa_stream_begin_write` — see [`set_begin_write_hook`].
    static BEGIN_WRITE_HOOK: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}

const WBUF_SIZE: usize = 1 << 16;

/// The tests serialize on this: the engine mirror, the log sink and the fake
/// server are process-global singletons (as in C — `obs->audio`, `blog`, the
/// pulse wrapper). nextest isolates every test in its own process; `cargo
/// test` shares them — the mutex makes both safe (the guard is held for the
/// test's duration; a panicking test releases it).
static TEST_MUTEX: Mutex<()> = Mutex::new(());

fn cfg<R>(f: impl FnOnce(&Cfg) -> R) -> R {
    CFG.with(|c| f(&c.borrow()))
}

fn record(event: PaEvent) {
    EVENTS.with(|e| e.borrow_mut().push(event));
}

// ------------------------------------------------------------- harness API

/// Reset all fake state, install the log capture + the fake resampler
/// factory and take the test-serialization mutex (hold the returned guard
/// for the test's duration). Call at the start of every test.
pub fn setup() -> MutexGuard<'static, ()> {
    let guard = TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    CFG.with(|c| *c.borrow_mut() = Cfg::default());
    STATS.with(|s| *s.borrow_mut() = Stats::default());
    EVENTS.with(|e| e.borrow_mut().clear());
    WBUF.with(|w| w.borrow_mut().clear());
    LOGS.with(|l| l.borrow_mut().clear());
    RESAMPLER_FAIL.with(|f| *f.borrow_mut() = false);
    RESAMPLE_FAIL.with(|f| *f.borrow_mut() = false);
    LAST_STREAM.with(|s| *s.borrow_mut() = None);
    DISCONNECT_HOOK.with(|h| *h.borrow_mut() = None);
    BEGIN_WRITE_HOOK.with(|h| *h.borrow_mut() = None);
    obs_audio_monitor_pulse::reset();
    set_log_handler(Some(capture_log));
    obs_audio_monitor_pulse::set_resampler_factory(Some(fake_resampler_factory));
    guard
}

/// Clear the observations (events + logs + the write buffer) but keep the
/// config + stats: for helpers that run several independent create/play/
/// destroy sequences inside one test (the mutex stays held by `setup`).
pub fn clear() {
    EVENTS.with(|e| e.borrow_mut().clear());
    LOGS.with(|l| l.borrow_mut().clear());
    WBUF.with(|w| w.borrow_mut().clear());
}

fn capture_log(level: Level, msg: &str) {
    LOGS.with(|l| l.borrow_mut().push((level, msg.to_owned())));
}

/// The captured `blog` lines (the C vectors' `log <level> <text>` lines).
pub fn logs() -> Vec<(Level, String)> {
    LOGS.with(|l| l.borrow().clone())
}

/// The log lines as `"<level> <text>"` strings (the vector format, minus the
/// `log ` prefix).
pub fn log_lines() -> Vec<String> {
    logs()
        .into_iter()
        .map(|(level, text)| {
            let name = match level {
                Level::Info => "info",
                Level::Warning => "warning",
                Level::Error => "error",
            };
            format!("{name} {text}")
        })
        .collect()
}

/// The observed playback-stream events, in order.
pub fn events() -> Vec<PaEvent> {
    EVENTS.with(|e| e.borrow().clone())
}

/// The written bytes of every `pa_stream_write`, in order (byte-exact).
pub fn writes() -> Vec<Vec<u8>> {
    events()
        .into_iter()
        .filter_map(|e| match e {
            PaEvent::Write { data, .. } => Some(data),
            _ => None,
        })
        .collect()
}

pub fn stats() -> Stats {
    STATS.with(|s| s.borrow().clone())
}

pub fn set_server(name: &str, version: &str, default_sink: Option<&str>) {
    CFG.with(|c| {
        let mut c = c.borrow_mut();
        c.server_name = name.to_owned();
        c.server_version = version.to_owned();
        c.default_sink = default_sink.map(str::to_owned);
    });
}

/// Add a sink (the script language's format names: `u8`/`s16`/`s32`/`f32`/
/// `s24`/`alaw` — anything else is a-law, as in the C runner).
pub fn add_sink(name: &str, desc: &str, format: &str, rate: u32, channels: u8) {
    let format = match format {
        "u8" => 0,
        "s16" => 3,
        "s32" => 7,
        "f32" => 5,
        "s24" => 9,
        _ => 1, // a-law
    };
    CFG.with(|c| {
        c.borrow_mut().sinks.push(Sink {
            name: name.to_owned(),
            desc: desc.to_owned(),
            format,
            rate,
            channels,
        })
    });
}

pub fn set_connect_fails(fails: bool) {
    CFG.with(|c| c.borrow_mut().connect_fails = fails);
}

pub fn set_ops_fail(fails: bool) {
    CFG.with(|c| c.borrow_mut().ops_fail = fails);
}

pub fn set_stream_new_fails(fails: bool) {
    CFG.with(|c| c.borrow_mut().stream_new_fails = fails);
}

pub fn set_connect_ret(ret: c_int) {
    CFG.with(|c| c.borrow_mut().connect_ret = ret);
}

pub fn set_begin_size(size: usize) {
    CFG.with(|c| c.borrow_mut().begin_size = size);
}

pub fn set_begin_ret(ret: c_int) {
    CFG.with(|c| c.borrow_mut().begin_ret = ret);
}

pub fn set_resampler_fail(fail: bool) {
    RESAMPLER_FAIL.with(|f| *f.borrow_mut() = fail);
}

/// Make the fake resampler's `resample` fail (the C
/// `audio_resampler_resample` returning `false` — the playback path skips
/// the packet, but the stream write still runs, S-055 R39). Distinct from
/// [`set_resampler_fail`] (the CREATE failure — `audio_resampler_create`
/// NULL). `setup()` clears it.
pub fn set_resample_fail(fail: bool) {
    RESAMPLE_FAIL.with(|f| *f.borrow_mut() = fail);
}

/// Install (or, with `None`, remove) the teardown probe hook — the callback
/// the fake fires inside `pa_stream_disconnect`. The lock-discipline test
/// probes the monitor's playback lock from here (the free routine's stream
/// teardown must run with the lock DROPPED —
/// `obs_audio_monitor_pulse::playback_lock_free`); `setup()` clears it. The
/// hook runs on the test thread, synchronously inside the teardown call.
pub fn set_disconnect_hook(hook: Option<Box<dyn Fn()>>) {
    DISCONNECT_HOOK.with(|h| *h.borrow_mut() = hook);
}

/// Install (or, with `None`, remove) the reentrant-feed hook — the callback
/// the fake fires inside `pa_stream_begin_write`, where `do_stream_write`
/// holds the monitor's playback lock. The try-lock-busy test fires the
/// source's capture callback from here (the engine firing on another thread
/// — the fake fires it synchronously); `setup()` clears it.
pub fn set_begin_write_hook(hook: Option<Box<dyn Fn()>>) {
    BEGIN_WRITE_HOOK.with(|h| *h.borrow_mut() = hook);
}

/// The most recent stream's pointer (the write-callback shape pin; the
/// stream is alive until the monitor unrefs it — fire before destroy).
pub fn last_stream() -> Option<*mut FakeStream> {
    LAST_STREAM.with(|s| *s.borrow())
}

/// Fire the most recent stream's stored write callback the way libpulse
/// would: `cb(stream, nbytes, userdata)` — the C `pa_stream_request_cb_t`
/// call shape (3 params, the byte count BEFORE the userdata; stream.h). The
/// port itself only ever clears the callback (`None`); this exercises the
/// shape the fake stores (the ABI pin — see the `PaStreamRequestCb` test).
pub fn fire_write_callback(nbytes: usize) {
    let Some(stream) = LAST_STREAM.with(|s| *s.borrow()) else {
        return;
    };
    // SAFETY: `stream` is a live fake stream (created by
    // pa_stream_new_with_proplist; the test fires before the monitor
    // destroys it); `write_cb`/`write_cb_ud` were stored by
    // pa_stream_set_write_callback.
    let (cb, ud) = unsafe { ((*stream).write_cb, (*stream).write_cb_ud) };
    if let Some(cb) = cb {
        // SAFETY: `cb` is the valid extern fn the test registered; `stream`/
        // `ud` are the live arguments (the C API's contract).
        unsafe { cb(stream, nbytes, ud) };
    }
}

/// Build FLOAT_PLANAR input planes from f32 slices (little-endian bytes —
/// the fake resampler + the C reference reinterpret them natively on LE).
pub fn float_planes(planes: &[&[f32]]) -> Vec<Vec<u8>> {
    planes
        .iter()
        .map(|p| p.iter().flat_map(|x| x.to_le_bytes()).collect())
        .collect()
}

/// An [`AudioInput`] over owned byte planes (the caller keeps the `Vec`s
/// alive for the feed).
/// Fire the source's capture callback with FLOAT_PLANAR input built from owned
/// byte planes. The slice array is local to this call (`AudioInput` borrows
/// it and the callback runs synchronously within the scope — the C
/// `ur_feed`: the engine fires a source's capture callbacks when it renders).
pub fn feed(source: &SourceState, frames: u32, byte_planes: &[Vec<u8>]) {
    let slices: Vec<&[u8]> = byte_planes.iter().map(Vec::as_slice).collect();
    source.feed(&AudioInput {
        frames,
        planes: &slices,
    });
}

// ------------------------------------------------------------- fake resampler

/// The conformance harness's fake resampler (`utilrest_stubs.c`): float
/// planar → interleaved target format at the same rate; the nearest input
/// plane per output channel; u8 `x*127+128`, s16 `x*32767`, s32
/// `x*2147483647`, float copy (no clamping — the scripts keep |x| < 1).
struct FakeResampler {
    to: ResampleInfo,
    from: ResampleInfo,
    buf: Vec<u8>,
}

impl Resampler for FakeResampler {
    fn resample(
        &mut self,
        input: &[&[u8]],
        in_frames: u32,
    ) -> Result<ResampleOutcome<'_>, ResamplerError> {
        if RESAMPLE_FAIL.with(|f| *f.borrow()) {
            // The C: `audio_resampler_resample` returned `false`.
            return Err(ResamplerError::Convert);
        }
        let ch = get_audio_channels(self.to.speakers) as usize;
        let fch = get_audio_channels(self.from.speakers) as usize;
        self.buf.clear();
        for f in 0..in_frames as usize {
            for c in 0..ch {
                // The C: `input[c < fch ? c : fch - 1]` — the nearest plane.
                let plane = input[if c < fch { c } else { fch - 1 }];
                let x = f32::from_le_bytes(plane[f * 4..f * 4 + 4].try_into().unwrap());
                match self.to.format {
                    // C: `(uint8_t)(x * 127.0f + 128.0f)` — the scripts keep
                    // |x| < 1, so the value stays in (1, 255).
                    AudioFormat::U8Bit => self.buf.push((x * 127.0 + 128.0) as u8),
                    // C: `(int16_t)(x * 32767.0f)` — truncation toward zero;
                    // via i64 for the (unreached) overflow wrap.
                    AudioFormat::Bit16 => self
                        .buf
                        .extend_from_slice(&((x * 32767.0) as i64 as i16).to_le_bytes()),
                    // C: `(int32_t)(x * 2147483647.0f)` — the f32 literal is
                    // 2^31 (the nearest f32), as in C.
                    AudioFormat::Bit32 => self
                        .buf
                        .extend_from_slice(&((x * 2147483647.0) as i64 as i32).to_le_bytes()),
                    AudioFormat::Float => self.buf.extend_from_slice(&x.to_le_bytes()),
                    _ => unreachable!("the monitor only creates native target formats"),
                }
            }
        }
        let mut planes: [&[u8]; MAX_AV_PLANES] = [&[]; MAX_AV_PLANES];
        planes[0] = &self.buf;
        Ok(ResampleOutcome {
            planes,
            frames: in_frames,
            ts_offset: 0,
        })
    }

    fn sample_info(&self) -> ResampleInfo {
        self.from
    }
}

/// The engine factory seam's test installation (C `ur_resampler_fail` →
/// `audio_resampler_create` returns NULL).
pub fn fake_resampler_factory(
    to: &ResampleInfo,
    from: &ResampleInfo,
) -> Result<Box<dyn Resampler>, ResamplerError> {
    if RESAMPLER_FAIL.with(|f| *f.borrow()) {
        return Err(ResamplerError::Create);
    }
    Ok(Box::new(FakeResampler {
        to: *to,
        from: *from,
        buf: Vec::new(),
    }))
}

// ------------------------------------------------------------- the fake pa_* surface
//
// The definitions the test binary links instead of the real libpulse server
// surface (the crate's FFI declares the same symbols). Signatures mirror the
// C API (the crate's `ffi` module); the pure helpers are NOT defined here
// (the real libpulse provides them). The handles are boxed fake state; the
// crate holds the only reference to each (the C ownership model).

/// The C's `LOOP_OK` macro: a NULL mainloop is counted, not crashed on.
macro_rules! loop_ok {
    ($m:expr) => {
        if $m.is_null() {
            STATS.with(|s| s.borrow_mut().null_mainloop_calls += 1);
            return;
        }
    };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_threaded_mainloop_new() -> *mut FakeMainloop {
    STATS.with(|s| s.borrow_mut().loops_created += 1);
    // The fake mainloop carries no state (the lock family is a no-op — see
    // the module docs); the pointer itself is the handle.
    Box::into_raw(Box::new(FakeMainloop))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_threaded_mainloop_start(_m: *mut FakeMainloop) -> c_int {
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_threaded_mainloop_stop(m: *mut FakeMainloop) {
    loop_ok!(m);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_threaded_mainloop_free(m: *mut FakeMainloop) {
    if m.is_null() {
        STATS.with(|s| s.borrow_mut().null_mainloop_calls += 1);
        return;
    }
    // SAFETY: `m` came from `pa_threaded_mainloop_new` (Box::into_raw) and is
    // freed exactly once (the wrapper unrefs the mainloop once per init).
    drop(unsafe { Box::from_raw(m) });
    STATS.with(|s| s.borrow_mut().loops_freed += 1);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_threaded_mainloop_lock(m: *mut FakeMainloop) {
    loop_ok!(m);
    // No-op: single-threaded tests (the C pafake's recursive mutex guards its
    // threaded model; the ported call paths never nest the lock).
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_threaded_mainloop_unlock(m: *mut FakeMainloop) {
    loop_ok!(m);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_threaded_mainloop_wait(m: *mut FakeMainloop) {
    loop_ok!(m);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_threaded_mainloop_signal(m: *mut FakeMainloop, _wait_for_accept: c_int) {
    loop_ok!(m);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_threaded_mainloop_get_api(m: *mut FakeMainloop) -> *mut FakeMainloopApi {
    if m.is_null() {
        STATS.with(|s| s.borrow_mut().null_mainloop_calls += 1);
        return std::ptr::null_mut();
    }
    // The C pafake casts the mainloop to the api pointer; never dereferenced
    // (handed back to pa_context_new_with_proplist, which ignores it).
    m.cast()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_context_new_with_proplist(
    _api: *mut FakeMainloopApi,
    _name: *const c_char,
    _p: *mut c_void,
) -> *mut FakeContext {
    STATS.with(|s| s.borrow_mut().contexts_created += 1);
    Box::into_raw(Box::new(FakeContext {
        state: 0, // PA_CONTEXT_UNCONNECTED
        cb: None,
        cbdata: std::ptr::null_mut(),
    }))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_context_set_state_callback(
    c: *mut FakeContext,
    cb: Option<unsafe extern "C" fn(*mut FakeContext, *mut c_void)>,
    d: *mut c_void,
) {
    if c.is_null() {
        return;
    }
    // SAFETY: `c` is a live fake context (created by pa_context_new_with_proplist,
    // not yet unrefed); the crate holds the only reference.
    unsafe {
        (*c).cb = cb;
        (*c).cbdata = d;
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_context_connect(
    c: *mut FakeContext,
    _server: *const c_char,
    _flags: u32,
    _spawn: *const c_void,
) -> c_int {
    if c.is_null() {
        return 0;
    }
    // SAFETY: `c` is a live fake context; the crate holds the only reference.
    let (cb, data) = unsafe {
        (*c).state = if cfg(|c| c.connect_fails) {
            CTX_FAILED
        } else {
            CTX_READY
        };
        ((*c).cb, (*c).cbdata)
    };
    // The C pafake fires the state callback on connect.
    if let Some(cb) = cb {
        // SAFETY: `cb` is the crate's state callback (a valid extern fn); `c`
        // is the live context and `data` the userdata the crate passed.
        unsafe { cb(c, data) };
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_context_get_state(c: *const FakeContext) -> c_int {
    // The C pafake: a NULL context reads FAILED.
    if c.is_null() {
        return CTX_FAILED;
    }
    // SAFETY: `c` is a live fake context; the crate holds the only reference.
    unsafe { (*c).state }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_context_disconnect(c: *mut FakeContext) {
    if !c.is_null() {
        // SAFETY: `c` is a live fake context; the crate holds the only reference.
        unsafe { (*c).state = CTX_TERMINATED };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_context_unref(c: *mut FakeContext) {
    if c.is_null() {
        return;
    }
    // SAFETY: `c` came from `pa_context_new_with_proplist` (Box::into_raw) and
    // is freed exactly once (the wrapper unrefs the context once per init).
    drop(unsafe { Box::from_raw(c) });
    STATS.with(|s| s.borrow_mut().contexts_freed += 1);
}

/// The C's `new_op`: NULL when the operations cannot start.
fn new_op() -> *mut FakeOperation {
    if cfg(|c| c.ops_fail) {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(FakeOperation))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_operation_get_state(_o: *const FakeOperation) -> c_int {
    // The fake operations complete synchronously (the C pafake: DONE at
    // creation).
    OP_DONE
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_operation_unref(o: *mut FakeOperation) {
    if !o.is_null() {
        // SAFETY: `o` came from `new_op` (Box::into_raw) and is freed exactly
        // once (the wrapper unrefs each operation once).
        drop(unsafe { Box::from_raw(o) });
    }
}

/// Build the fake's sink-info struct for a configured sink and run `f` with it
/// (the name/desc CStrings live for the synchronous call).
fn with_sink<R>(sink: &Sink, f: impl FnOnce(*const FakeSinkInfo) -> R) -> R {
    let name = CString::new(sink.name.as_str()).unwrap();
    let desc = CString::new(sink.desc.as_str()).unwrap();
    let info = FakeSinkInfo {
        name: name.as_ptr(),
        index: 0,
        description: desc.as_ptr(),
        sample_spec: FakeSampleSpec {
            format: sink.format,
            rate: sink.rate,
            channels: sink.channels,
        },
    };
    f(&info)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_context_get_sink_info_list(
    c: *mut FakeContext,
    cb: Option<unsafe extern "C" fn(*mut FakeContext, *const FakeSinkInfo, c_int, *mut c_void)>,
    d: *mut c_void,
) -> *mut FakeOperation {
    let Some(cb) = cb else {
        return std::ptr::null_mut();
    };
    let op = new_op();
    if op.is_null() {
        return op;
    }
    // The C pafake: every sink, then the terminating eol > 0 call.
    for sink in cfg(|c| c.sinks.clone()) {
        with_sink(&sink, |info| {
            // SAFETY: `cb` is the crate's sink callback; `c`/`info`/`d` are the
            // live arguments the C API passes (the query is synchronous).
            unsafe { cb(c, info, 0, d) };
        });
    }
    // SAFETY: as above; the terminating call passes a NULL info + eol > 0.
    unsafe { cb(c, std::ptr::null(), 1, d) };
    op
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_context_get_sink_info_by_name(
    c: *mut FakeContext,
    name: *const c_char,
    cb: Option<unsafe extern "C" fn(*mut FakeContext, *const FakeSinkInfo, c_int, *mut c_void)>,
    d: *mut c_void,
) -> *mut FakeOperation {
    let Some(cb) = cb else {
        return std::ptr::null_mut();
    };
    let op = new_op();
    if op.is_null() {
        return op;
    }
    let name = if name.is_null() {
        String::new()
    } else {
        // SAFETY: `name` is a NUL-terminated C string owned by the crate for
        // the synchronous query.
        unsafe { CStr::from_ptr(name) }
            .to_string_lossy()
            .into_owned()
    };
    // The C pafake: the match (sink call + terminator) or the error callback
    // (eol < 0) for an unknown name.
    let found = cfg(|c| c.sinks.iter().find(|s| s.name == name).cloned());
    match found {
        Some(sink) => with_sink(&sink, |info| {
            // SAFETY: `cb` is the crate's sink callback; the query is synchronous.
            unsafe {
                cb(c, info, 0, d);
                cb(c, std::ptr::null(), 1, d);
            }
        }),
        None => {
            // SAFETY: as above; the unknown-name error passes NULL + eol < 0.
            unsafe { cb(c, std::ptr::null(), -1, d) }
        }
    }
    op
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_context_get_server_info(
    c: *mut FakeContext,
    cb: Option<unsafe extern "C" fn(*mut FakeContext, *const FakeServerInfo, *mut c_void)>,
    d: *mut c_void,
) -> *mut FakeOperation {
    let Some(cb) = cb else {
        return std::ptr::null_mut();
    };
    let op = new_op();
    if op.is_null() {
        return op;
    }
    let (server_name, server_version, default_sink) = cfg(|c| {
        (
            c.server_name.clone(),
            c.server_version.clone(),
            c.default_sink.clone(),
        )
    });
    let name = CString::new(server_name).unwrap();
    let version = CString::new(server_version).unwrap();
    let default = default_sink.map(|s| CString::new(s).unwrap());
    let info = FakeServerInfo {
        user_name: std::ptr::null(),
        host_name: std::ptr::null(),
        server_version: version.as_ptr(),
        server_name: name.as_ptr(),
        sample_spec: FakeSampleSpec {
            format: 0,
            rate: 0,
            channels: 0,
        },
        default_sink_name: default.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
    };
    // SAFETY: `cb` is the crate's server callback; `c`/`info`/`d` are the live
    // arguments the C API passes (the query is synchronous).
    unsafe { cb(c, &info, d) };
    op
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_stream_new_with_proplist(
    _c: *mut FakeContext,
    name: *const c_char,
    ss: *const FakeSampleSpec,
    map: *const FakeChannelMap,
    _p: *mut c_void,
) -> *mut FakeStream {
    if cfg(|c| c.stream_new_fails) {
        return std::ptr::null_mut();
    }
    let name = if name.is_null() {
        String::new()
    } else {
        // SAFETY: `name` is a NUL-terminated C string owned by the crate for
        // the synchronous call.
        unsafe { CStr::from_ptr(name) }
            .to_string_lossy()
            .into_owned()
    };
    // SAFETY: `ss` is the crate's sample spec (owned for the synchronous call).
    let spec = unsafe { &*ss };
    // SAFETY: `map` is the crate's channel map (owned for the synchronous call).
    let map = unsafe { &*map };
    record(PaEvent::StreamNew {
        name,
        format: spec.format,
        rate: spec.rate,
        channels: spec.channels,
        map_channels: map.channels,
        map0: map.map[0],
        map3: map.map[3],
        map4: map.map[4],
    });
    let stream = Box::into_raw(Box::new(FakeStream {
        refs: 1,
        corked: false,
        connected: false,
        write_cb: None,
        write_cb_ud: std::ptr::null_mut(),
    }));
    LAST_STREAM.with(|s| *s.borrow_mut() = Some(stream));
    stream
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_stream_connect_playback(
    s: *mut FakeStream,
    dev: *const c_char,
    attr: *const FakeBufferAttr,
    flags: u32,
    _volume: *const c_void,
    _sync: *mut FakeStream,
) -> c_int {
    let dev = if dev.is_null() {
        String::new()
    } else {
        // SAFETY: `dev` is a NUL-terminated C string owned by the crate for
        // the synchronous call.
        unsafe { CStr::from_ptr(dev) }
            .to_string_lossy()
            .into_owned()
    };
    // SAFETY: `attr` is owned by the crate for the synchronous call.
    let attr = unsafe { &*attr };
    record(PaEvent::StreamConnect {
        dev,
        tlength: attr.tlength,
        fragsize: attr.fragsize,
        maxlength: attr.maxlength,
        minreq: attr.minreq,
        prebuf: attr.prebuf,
        flags,
    });
    let ret = cfg(|c| c.connect_ret);
    if ret < 0 {
        return ret;
    }
    if !s.is_null() {
        // SAFETY: `s` is a live fake stream (created by pa_stream_new_with_proplist,
        // not yet unrefed); the crate holds the only reference.
        unsafe {
            (*s).connected = true;
            (*s).corked = flags & STREAM_START_CORKED != 0;
        }
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pa_stream_set_write_callback(
    s: *mut FakeStream,
    cb: Option<unsafe extern "C" fn(*mut FakeStream, usize, *mut c_void)>,
    d: *mut c_void,
) {
    record(PaEvent::WriteCallbackSet { set: cb.is_some() });
    if !s.is_null() {
        // SAFETY: `s` is a live fake stream (created by
        // pa_stream_new_with_proplist, not yet unrefed); the crate holds the
        // only reference.
        unsafe {
            (*s).write_cb = cb;
            (*s).write_cb_ud = d;
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_stream_disconnect(s: *mut FakeStream) -> c_int {
    record(PaEvent::Disconnect);
    if !s.is_null() {
        // SAFETY: `s` is a live fake stream; the crate holds the only reference.
        unsafe { (*s).connected = false };
    }
    // The lock-discipline probe hook (if installed): it runs inside the
    // teardown, where the free routine must hold NO playback lock.
    DISCONNECT_HOOK.with(|h| {
        if let Some(hook) = h.borrow().as_ref() {
            hook();
        }
    });
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_stream_unref(s: *mut FakeStream) {
    record(PaEvent::StreamUnref);
    if s.is_null() {
        return;
    }
    // The C pafake decrements refs and frees at <= 0; the monitor unrefs each
    // stream exactly once (stop_playback takes it first).
    // SAFETY: `s` came from `pa_stream_new_with_proplist` (Box::into_raw) and
    // is freed exactly once.
    let state = unsafe { Box::from_raw(s) };
    if state.refs <= 1 {
        drop(state);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_stream_set_buffer_attr(
    _s: *mut FakeStream,
    a: *const FakeBufferAttr,
    _cb: Option<unsafe extern "C" fn(*mut FakeStream, c_int, *mut c_void)>,
    _d: *mut c_void,
) -> *mut FakeOperation {
    // SAFETY: `a` is owned by the crate for the synchronous call.
    let a = unsafe { &*a };
    record(PaEvent::SetBufferAttr {
        tlength: a.tlength,
        fragsize: a.fragsize,
        maxlength: a.maxlength,
        minreq: a.minreq,
        prebuf: a.prebuf,
    });
    // The C pafake returns NULL (the monitor ignores it).
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_stream_is_corked(s: *const FakeStream) -> c_int {
    if s.is_null() {
        return 0;
    }
    // SAFETY: `s` is a live fake stream; the crate holds the only reference.
    if unsafe { (*s).corked } { 1 } else { 0 }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_stream_cork(
    s: *mut FakeStream,
    b: c_int,
    _cb: Option<unsafe extern "C" fn(*mut FakeStream, c_int, *mut c_void)>,
    _d: *mut c_void,
) -> *mut FakeOperation {
    if !s.is_null() {
        // SAFETY: `s` is a live fake stream; the crate holds the only reference.
        unsafe { (*s).corked = b != 0 };
    }
    record(PaEvent::Cork { corked: b != 0 });
    std::ptr::null_mut()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_stream_begin_write(
    _s: *mut FakeStream,
    data: *mut *mut c_void,
    nbytes: *mut usize,
) -> c_int {
    // The reentrant-feed hook (if installed): it runs while `do_stream_write`
    // holds the playback lock — a capture callback fired from here hits the
    // try-lock-busy path (S-055 R39).
    BEGIN_WRITE_HOOK.with(|h| {
        if let Some(hook) = h.borrow().as_ref() {
            hook();
        }
    });
    let (begin_ret, begin_size) = cfg(|c| (c.begin_ret, c.begin_size));
    if begin_ret != 0 {
        record(PaEvent::BeginWriteFail);
        return begin_ret;
    }
    // The C pafake: the configured size (if any), clamped to the wbuf.
    let mut n = if begin_size != 0 {
        begin_size
    } else {
        // SAFETY: `nbytes` is the crate's out param (live for the call); the
        // C pafake reads the offered size from it.
        unsafe { *nbytes }
    };
    if n > WBUF_SIZE {
        n = WBUF_SIZE;
    }
    WBUF.with(|w| {
        let mut w = w.borrow_mut();
        if w.len() < n {
            w.resize(n, 0);
        }
    });
    let ptr = WBUF.with(|w| w.borrow().as_ptr()).cast_mut();
    // SAFETY: `data`/`nbytes` are the crate's out params (live for the call);
    // `ptr` is the wbuf pointer — valid until `pa_stream_write` (the test is
    // single-threaded; nothing resizes the wbuf between the two calls).
    unsafe {
        *data = ptr.cast();
        *nbytes = n;
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_stream_cancel_write(_s: *mut FakeStream) -> c_int {
    record(PaEvent::CancelWrite);
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pa_stream_write(
    _s: *mut FakeStream,
    _data: *const c_void,
    length: usize,
    _free_cb: Option<unsafe extern "C" fn(*mut c_void)>,
    _offset: i64,
    _mode: c_int,
) -> c_int {
    // The C pafake logs a 24-byte hex prefix; the fake records the full bytes
    // from the wbuf (the byte-exact assertions need them).
    let data = WBUF.with(|w| w.borrow()[..length.min(WBUF_SIZE)].to_vec());
    record(PaEvent::Write {
        bytes: length,
        data,
    });
    0
}
