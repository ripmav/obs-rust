//! Raw libpulse FFI — the surface the PulseAudio monitoring backend uses
//! (S-055 §7). Hand-written `extern "C"` declarations + `repr(C)` mirrors of
//! the libpulse types the backend passes or receives (ADR 0005 rule 1: this
//! is a platform audio crate; every `unsafe` block carries a SAFETY comment).
//!
//! The mirrors are pinned to the system libpulse headers (17.0 on the CI
//! hosts — the same library the conformance harness links). [`PaSinkInfo`]
//! and [`PaServerInfo`] are **prefix mirrors**: truncated after the last
//! field the backend reads (the C structs continue; the truncated tail is
//! never dereferenced through these mirrors).
//!
//! The pure helpers (`pa_sample_spec_valid`, `pa_frame_size`,
//! `pa_usec_to_bytes`, `pa_sample_format_to_string`) and the proplist API are
//! the **real** libpulse functions — the conformance harness uses the real
//! ones too (S-055 §10), so the format names (`float32le`, `aLaw`, `s24le`)
//! and the tlength arithmetic come from the same implementation the C vectors
//! were generated with. Note `pa_usec_to_bytes` truncates the frame count
//! before multiplying by the frame size (the S-055 R37 formula is an
//! approximation of it — e.g. u8 100 Hz stereo gives 4 bytes, not 5).

use std::os::raw::{c_char, c_int, c_void};

// ---- sample format (C `enum pa_sample_format`, sample.h) ----

/// C `pa_sample_format_t` (an `int` enum).
pub type PaSampleFormat = c_int;

/// C `PA_SAMPLE_U8`.
pub const PA_SAMPLE_U8: PaSampleFormat = 0;
/// C `PA_SAMPLE_S16LE`.
pub const PA_SAMPLE_S16LE: PaSampleFormat = 3;
/// C `PA_SAMPLE_FLOAT32LE`.
pub const PA_SAMPLE_FLOAT32LE: PaSampleFormat = 5;
/// C `PA_SAMPLE_S32LE`.
pub const PA_SAMPLE_S32LE: PaSampleFormat = 7;
/// C `PA_SAMPLE_INVALID`.
pub const PA_SAMPLE_INVALID: PaSampleFormat = -1;
// (PA_SAMPLE_ALAW: C's `pulseaudio_to_obs_audio_format` has no ALAW arm
// (`default: AUDIO_FORMAT_UNKNOWN`); the port's catch-all reproduces that and
// the aLaw→float32 fallback is pinned by the vector + test — dropped, dead
// surface. Note the libpulse 17 enum interleaves ULAW/BE variants: U8=0,
// ALAW=1, ULAW=2, S16LE=3, S16BE=4, FLOAT32LE=5, FLOAT32BE=6, S32LE=7.)

/// C `struct pa_sample_spec` (sample.h).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PaSampleSpec {
    /// C `format`.
    pub format: PaSampleFormat,
    /// C `rate`.
    pub rate: u32,
    /// C `channels`.
    pub channels: u8,
}

// ---- channel positions (C `enum pa_channel_position`, channelmap.h) ----

/// C `pa_channel_position_t` (an `int` enum).
pub type PaChannelPosition = c_int;

/// C `PA_CHANNEL_POSITION_MONO`.
pub const PA_CHANNEL_POSITION_MONO: PaChannelPosition = 0;
/// C `PA_CHANNEL_POSITION_FRONT_LEFT`.
pub const PA_CHANNEL_POSITION_FRONT_LEFT: PaChannelPosition = 1;
/// C `PA_CHANNEL_POSITION_FRONT_RIGHT`.
pub const PA_CHANNEL_POSITION_FRONT_RIGHT: PaChannelPosition = 2;
/// C `PA_CHANNEL_POSITION_FRONT_CENTER`.
pub const PA_CHANNEL_POSITION_FRONT_CENTER: PaChannelPosition = 3;
/// C `PA_CHANNEL_POSITION_REAR_CENTER`.
pub const PA_CHANNEL_POSITION_REAR_CENTER: PaChannelPosition = 4;
/// C `PA_CHANNEL_POSITION_REAR_LEFT`.
pub const PA_CHANNEL_POSITION_REAR_LEFT: PaChannelPosition = 5;
/// C `PA_CHANNEL_POSITION_REAR_RIGHT`.
pub const PA_CHANNEL_POSITION_REAR_RIGHT: PaChannelPosition = 6;
/// C `PA_CHANNEL_POSITION_LFE`.
pub const PA_CHANNEL_POSITION_LFE: PaChannelPosition = 7;
/// C `PA_CHANNEL_POSITION_SIDE_LEFT`.
pub const PA_CHANNEL_POSITION_SIDE_LEFT: PaChannelPosition = 10;
/// C `PA_CHANNEL_POSITION_SIDE_RIGHT`.
pub const PA_CHANNEL_POSITION_SIDE_RIGHT: PaChannelPosition = 11;

/// C `PA_CHANNELS_MAX` (sample.h).
pub const PA_CHANNELS_MAX: usize = 32;

/// C `struct pa_channel_map` (channelmap.h).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PaChannelMap {
    /// C `channels`.
    pub channels: u8,
    /// C `map[PA_CHANNELS_MAX]`.
    pub map: [PaChannelPosition; PA_CHANNELS_MAX],
}

// ---- buffer attributes (C `struct pa_buffer_attr`, def.h — note the field
// order: maxlength, tlength, prebuf, minreq, fragsize) ----

/// C `struct pa_buffer_attr` (def.h).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct PaBufferAttr {
    /// C `maxlength`.
    pub maxlength: u32,
    /// C `tlength`.
    pub tlength: u32,
    /// C `prebuf`.
    pub prebuf: u32,
    /// C `minreq`.
    pub minreq: u32,
    /// C `fragsize`.
    pub fragsize: u32,
}

// ---- stream flags (C `enum pa_stream_flags`, def.h) ----

/// C `pa_stream_flags_t` (an unsigned enum).
pub type PaStreamFlags = u32;

/// C `PA_STREAM_START_CORKED` (0x1).
pub const PA_STREAM_START_CORKED: PaStreamFlags = 0x0001;
/// C `PA_STREAM_INTERPOLATE_TIMING` (0x2).
pub const PA_STREAM_INTERPOLATE_TIMING: PaStreamFlags = 0x0002;
/// C `PA_STREAM_AUTO_TIMING_UPDATE` (0x8).
pub const PA_STREAM_AUTO_TIMING_UPDATE: PaStreamFlags = 0x0008;

// ---- context state (C `enum pa_context_state`, def.h) ----

/// C `pa_context_state_t` (an `int` enum).
pub type PaContextState = c_int;

const PA_CONTEXT_CONNECTING: PaContextState = 1;
const PA_CONTEXT_AUTHORIZING: PaContextState = 2;
const PA_CONTEXT_SETTING_NAME: PaContextState = 3;

/// C `PA_CONTEXT_READY`.
pub const PA_CONTEXT_READY: PaContextState = 4;
// The remaining states (FAILED = 5, TERMINATED = 6) are only named by C's
// `PA_CONTEXT_IS_GOOD` — [`context_is_good`] below covers the contract.

/// C `PA_CONTEXT_IS_GOOD` (def.h): a state the connection can operate from.
pub const fn context_is_good(state: PaContextState) -> bool {
    matches!(
        state,
        PA_CONTEXT_CONNECTING | PA_CONTEXT_AUTHORIZING | PA_CONTEXT_SETTING_NAME | PA_CONTEXT_READY
    )
}

/// C `pa_context_flags_t` (an unsigned enum).
pub type PaContextFlags = u32;

/// C `PA_CONTEXT_NOAUTOSPAWN` (0x1) — the wrapper connects with this (S-055 R32).
pub const PA_CONTEXT_NOAUTOSPAWN: PaContextFlags = 0x0001;

// ---- operation state (C `enum pa_operation_state`, def.h) ----

/// C `pa_operation_state_t` (an `int` enum).
pub type PaOperationState = c_int;

/// C `PA_OPERATION_RUNNING`.
pub const PA_OPERATION_RUNNING: PaOperationState = 0;

// ---- seek mode (C `enum pa_seek_mode`, def.h) ----

/// C `pa_seek_mode_t` (an `int` enum).
pub type PaSeekMode = c_int;

/// C `PA_SEEK_RELATIVE`.
pub const PA_SEEK_RELATIVE: PaSeekMode = 0;

// ---- opaque handles (never dereferenced here — the library owns them) ----

/// C `pa_threaded_mainloop` (opaque).
pub enum PaThreadedMainloop {}
/// C `pa_context` (opaque).
pub enum PaContext {}
/// C `pa_operation` (opaque).
pub enum PaOperation {}
/// C `pa_stream` (opaque).
pub enum PaStream {}
/// C `pa_proplist` (opaque).
pub enum PaProplist {}
/// C `pa_mainloop_api` (opaque — only passed back to `pa_context_new_with_proplist`).
pub enum PaMainloopApi {}

// ---- callback types ----

/// C `pa_context_notify_cb_t`.
pub type PaContextNotifyCb = Option<unsafe extern "C" fn(*mut PaContext, *mut c_void)>;
/// C `pa_sink_info_cb_t`.
pub type PaSinkInfoCb =
    Option<unsafe extern "C" fn(*mut PaContext, *const PaSinkInfo, c_int, *mut c_void)>;
/// C `pa_server_info_cb_t`.
pub type PaServerInfoCb =
    Option<unsafe extern "C" fn(*mut PaContext, *const PaServerInfo, *mut c_void)>;
/// C `pa_stream_request_cb_t` (stream.h): `void (*)(pa_stream *p, size_t
/// nbytes, void *userdata)` — 3 params, the byte count BEFORE the userdata.
/// Only `None` is ever passed today (the monitor clears the callback in
/// `stop_playback`, as in C); the shape is pinned by the
/// `stream_request_cb_shape_matches_c` test + the fake's
/// `fire_write_callback` (a wrong shape would be silent ABI corruption for
/// a future `Some(...)`).
pub type PaStreamRequestCb = Option<unsafe extern "C" fn(*mut PaStream, usize, *mut c_void)>;
/// C `pa_stream_success_cb_t`.
pub type PaStreamSuccessCb = Option<unsafe extern "C" fn(*mut PaStream, c_int, *mut c_void)>;
/// C `pa_free_cb_t`.
pub type PaFreeCb = Option<unsafe extern "C" fn(*mut c_void)>;

// ---- introspect structs (prefix mirrors — see the module docs) ----

/// C `struct pa_sink_info` (introspect.h) — truncated after `sample_spec`
/// (the backend reads `name`/`description`/`sample_spec` only; the C struct
/// continues with `channel_map`, `owner_module`, ...).
#[repr(C)]
pub struct PaSinkInfo {
    /// C `name`.
    pub name: *const c_char,
    /// C `index`.
    pub index: u32,
    /// C `description`.
    pub description: *const c_char,
    /// C `sample_spec`.
    pub sample_spec: PaSampleSpec,
}

/// C `struct pa_server_info` (introspect.h) — truncated after
/// `default_sink_name` (the backend reads `server_name`/`server_version`/
/// `default_sink_name` only; the C struct continues with
/// `default_source_name`, `cookie`, `channel_map`).
#[repr(C)]
pub struct PaServerInfo {
    /// C `user_name`.
    pub user_name: *const c_char,
    /// C `host_name`.
    pub host_name: *const c_char,
    /// C `server_version`.
    pub server_version: *const c_char,
    /// C `server_name`.
    pub server_name: *const c_char,
    /// C `sample_spec`.
    pub sample_spec: PaSampleSpec,
    /// C `default_sink_name`.
    pub default_sink_name: *const c_char,
}

// SAFETY: the declarations mirror the libpulse C API (the signatures were
// verified against the system headers, 17.0); calling them follows the C
// contract documented at each site.
unsafe extern "C" {
    // -- threaded mainloop (thread-mainloop.h) --
    pub fn pa_threaded_mainloop_new() -> *mut PaThreadedMainloop;
    pub fn pa_threaded_mainloop_start(m: *mut PaThreadedMainloop) -> c_int;
    pub fn pa_threaded_mainloop_stop(m: *mut PaThreadedMainloop);
    pub fn pa_threaded_mainloop_free(m: *mut PaThreadedMainloop);
    pub fn pa_threaded_mainloop_lock(m: *mut PaThreadedMainloop);
    pub fn pa_threaded_mainloop_unlock(m: *mut PaThreadedMainloop);
    pub fn pa_threaded_mainloop_wait(m: *mut PaThreadedMainloop);
    pub fn pa_threaded_mainloop_signal(m: *mut PaThreadedMainloop, wait_for_accept: c_int);
    // (pa_threaded_mainloop_accept: the C wrapper declares pulseaudio_accept,
    // but nothing in the monitoring backend calls it — dropped, dead surface.)
    pub fn pa_threaded_mainloop_get_api(m: *mut PaThreadedMainloop) -> *mut PaMainloopApi;

    // -- context (context.h) --
    pub fn pa_context_new_with_proplist(
        api: *mut PaMainloopApi,
        name: *const c_char,
        p: *mut PaProplist,
    ) -> *mut PaContext;
    pub fn pa_context_set_state_callback(c: *mut PaContext, cb: PaContextNotifyCb, d: *mut c_void);
    pub fn pa_context_connect(
        c: *mut PaContext,
        server: *const c_char,
        flags: PaContextFlags,
        spawn: *const c_void,
    ) -> c_int;
    pub fn pa_context_get_state(c: *const PaContext) -> PaContextState;
    pub fn pa_context_disconnect(c: *mut PaContext);
    pub fn pa_context_unref(c: *mut PaContext);

    // -- introspect (introspect.h) --
    pub fn pa_context_get_sink_info_list(
        c: *mut PaContext,
        cb: PaSinkInfoCb,
        d: *mut c_void,
    ) -> *mut PaOperation;
    pub fn pa_context_get_sink_info_by_name(
        c: *mut PaContext,
        name: *const c_char,
        cb: PaSinkInfoCb,
        d: *mut c_void,
    ) -> *mut PaOperation;
    pub fn pa_context_get_server_info(
        c: *mut PaContext,
        cb: PaServerInfoCb,
        d: *mut c_void,
    ) -> *mut PaOperation;
    pub fn pa_operation_get_state(o: *const PaOperation) -> PaOperationState;
    pub fn pa_operation_unref(o: *mut PaOperation);

    // -- stream (stream.h) --
    pub fn pa_stream_new_with_proplist(
        c: *mut PaContext,
        name: *const c_char,
        ss: *const PaSampleSpec,
        map: *const PaChannelMap,
        p: *mut PaProplist,
    ) -> *mut PaStream;
    pub fn pa_stream_connect_playback(
        s: *mut PaStream,
        dev: *const c_char,
        attr: *const PaBufferAttr,
        flags: PaStreamFlags,
        volume: *const c_void,
        sync: *mut PaStream,
    ) -> c_int;
    pub fn pa_stream_set_write_callback(s: *mut PaStream, cb: PaStreamRequestCb, d: *mut c_void);
    pub fn pa_stream_disconnect(s: *mut PaStream) -> c_int;
    pub fn pa_stream_unref(s: *mut PaStream);
    pub fn pa_stream_set_buffer_attr(
        s: *mut PaStream,
        a: *const PaBufferAttr,
        cb: PaStreamSuccessCb,
        d: *mut c_void,
    ) -> *mut PaOperation;
    pub fn pa_stream_is_corked(s: *const PaStream) -> c_int;
    pub fn pa_stream_cork(
        s: *mut PaStream,
        b: c_int,
        cb: PaStreamSuccessCb,
        d: *mut c_void,
    ) -> *mut PaOperation;
    pub fn pa_stream_begin_write(
        s: *mut PaStream,
        data: *mut *mut c_void,
        nbytes: *mut usize,
    ) -> c_int;
    pub fn pa_stream_cancel_write(s: *mut PaStream) -> c_int;
    pub fn pa_stream_write(
        s: *mut PaStream,
        data: *const c_void,
        length: usize,
        free_cb: PaFreeCb,
        offset: i64,
        mode: PaSeekMode,
    ) -> c_int;

    // -- proplist (proplist.h) --
    pub fn pa_proplist_new() -> *mut PaProplist;
    pub fn pa_proplist_sets(p: *mut PaProplist, key: *const c_char, value: *const c_char) -> c_int;
    pub fn pa_proplist_free(p: *mut PaProplist);

    // -- pure helpers (sample.h) — the real libpulse (S-055 §10) --
    pub fn pa_sample_spec_valid(ss: *const PaSampleSpec) -> c_int;
    /// C `pa_frame_size` — **asserts a valid spec** (the caller checks
    /// `pa_sample_spec_valid` first, as the C monitor does).
    pub fn pa_frame_size(ss: *const PaSampleSpec) -> usize;
    pub fn pa_usec_to_bytes(t: u64, ss: *const PaSampleSpec) -> usize;
    /// C `pa_sample_format_to_string` — returns NULL for an invalid format
    /// (glibc's `printf("%s", NULL)` prints `(null)`; the port matches).
    pub fn pa_sample_format_to_string(f: PaSampleFormat) -> *const c_char;
}
// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    //! The real-libpulse helper semantics the port relies on — the same
    //! library the C conformance vectors were generated with (S-055 §10).
    //! These also verify the [`PaSampleSpec`] layout mirror (a wrong layout
    //! would read garbage rates/channels and fail the assertions).

    use super::*;

    #[test]
    fn usec_to_bytes_truncates_the_frame_count_first() {
        // The S-055 R37 formula ("rate * channels * bytes * 25000 / 1e6") is
        // an approximation: the real libpulse computes the frame count first
        // (truncating), then multiplies by the frame size. The vectors pin
        // the real values (pulse_monitor_formats: u8 100 Hz stereo -> 4,
        // not 5).
        let u8_stereo = PaSampleSpec {
            format: PA_SAMPLE_U8,
            rate: 100,
            channels: 2,
        };
        // SAFETY: `u8_stereo` is a local, live for the call; the spec is valid.
        assert_eq!(unsafe { pa_usec_to_bytes(25000, &u8_stereo) }, 4);
        let s16_stereo = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate: 100,
            channels: 2,
        };
        // SAFETY: as above.
        assert_eq!(unsafe { pa_usec_to_bytes(25000, &s16_stereo) }, 8);
        let f32_48k = PaSampleSpec {
            format: PA_SAMPLE_FLOAT32LE,
            rate: 48000,
            channels: 2,
        };
        // SAFETY: as above.
        assert_eq!(unsafe { pa_usec_to_bytes(25000, &f32_48k) }, 9600);
    }

    #[test]
    fn frame_size_and_validity() {
        let spec = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate: 44100,
            channels: 2,
        };
        // SAFETY: `spec` is a local, live for the call; the spec is valid.
        assert_eq!(unsafe { pa_frame_size(&spec) }, 4);
        // SAFETY: as above.
        assert_eq!(unsafe { pa_sample_spec_valid(&spec) }, 1);
        // rate 0 is invalid (the pulse_monitor_errors "bad_rate" case).
        let bad = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate: 0,
            channels: 2,
        };
        // SAFETY: `bad` is a local, live for the call.
        assert_eq!(unsafe { pa_sample_spec_valid(&bad) }, 0);
    }

    #[test]
    fn format_names() {
        // The C log text uses these names (Q-6 pins "float32le"/"aLaw"/"s24le").
        let name = |f| {
            // SAFETY: `pa_sample_format_to_string` returns a static, NUL-
            // terminated string for a valid format (the test passes valid ones).
            unsafe { std::ffi::CStr::from_ptr(pa_sample_format_to_string(f)) }
                .to_str()
                .unwrap()
        };
        assert_eq!(name(PA_SAMPLE_U8), "u8");
        assert_eq!(name(PA_SAMPLE_S16LE), "s16le");
        assert_eq!(name(PA_SAMPLE_FLOAT32LE), "float32le");
        assert_eq!(name(PA_SAMPLE_S32LE), "s32le");
        // SAFETY: s24le/a-law are valid formats (static strings).
        assert_eq!(name(9), "s24le");
        assert_eq!(name(1), "aLaw");
        // An invalid format returns NULL (glibc's printf renders "(null)").
        // SAFETY: PA_SAMPLE_INVALID is a valid enum value; the result is NULL.
        assert!(unsafe { pa_sample_format_to_string(PA_SAMPLE_INVALID) }.is_null());
    }

    #[test]
    fn stream_request_cb_shape_matches_c() {
        // The C ABI pin (stream.h: `typedef void (*pa_stream_request_cb_t)
        // (pa_stream *p, size_t nbytes, void *userdata);`) — 3 params, the
        // byte count BEFORE the userdata. A 4-param (or reordered)
        // [`PaStreamRequestCb`] alias would not accept this fn item — the
        // assignment below fails to compile. (The port itself only ever
        // passes `None` — the write callback is cleared in `stop_playback`,
        // as in C; the fake's `fire_write_callback` exercises the call shape
        // — the `stream_request_cb_call_shape` test.)
        unsafe extern "C" fn request_cb(_p: *mut PaStream, _nbytes: usize, _ud: *mut c_void) {}
        let _cb: PaStreamRequestCb = Some(request_cb);
        let _none: PaStreamRequestCb = None;
    }
}
