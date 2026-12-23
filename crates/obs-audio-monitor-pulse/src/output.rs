//! Port of `pulseaudio-output.c` (S-055 §7.3–§7.5): the monitor
//! (`PulseMonitor`, C `struct audio_monitor`), its lifecycle
//! (create/reset/destroy), the playback path (the source's capture callback →
//! resample → volume → pending queue → stream write) and the format
//! negotiation.
//!
//! Reference defects and quirks handled here (S-055 §8):
//!
//! - **D-2** (refcount wrap): the C `audio_monitor_create` failure path calls
//!   `pulseaudio_unref()` even when `pulseaudio_init()` never ran, wrapping
//!   the unsigned counter — later monitoring runs against a NULL mainloop.
//!   The port pairs every `unref` with the `init` that ran (`initialized`),
//!   so a failed create leaves the counter untouched and the wrapper keeps
//!   working (the `pulse_monitor_refcount_defect` vector's required
//!   behaviour).
//! - **D-3** (failed reset): the C `audio_monitor_reset` frees the old
//!   monitor's resources in place but leaves dangling `device`/`resampler`
//!   pointers, so a later destroy double-frees them. The port's free routine
//!   clears all owned state, so after a failed reset the monitor is inert and
//!   safe to destroy (the required behaviour).
//! - **D-4** (`%c` log): the C "channels not supported" log prints the channel
//!   counts with `%c` (raw control characters). The port prints the numbers —
//!   the documented deviation (S-055 §8: "Required: print the numbers").
//! - **Q-3** (unconditional callback removal): the free routine removes the
//!   capture callback even for a monitor that never added it (a failed
//!   create) — not guarded on "did we add one".
//! - **Q-5** (`devices_match` asymmetry): the capture side compares as-is,
//!   the output side gets `.monitor` appended (implemented in `wrapper`).
//! - **Q-6** (log typos): the C's missing space in "not supported by OBS,using
//!   ..." is part of the vector text — matched.

use std::collections::VecDeque;
use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_void};
use std::ptr::NonNull;
use std::sync::Mutex;

use obs_media_io::enums::{AudioFormat, ResampleInfo, SpeakerLayout};
use obs_media_io::resampler::Resampler;

use crate::engine;
use crate::ffi;
use crate::log::{self, Level};
use crate::source::{AudioInput, SourceState};
use crate::wrapper;

/// C `math-defs.h`: `EPSILON` 1e-4f; `close_float(f1, f2, eps)` is
/// `fabsf(f1 - f2) <= eps` — the volume scaling skips when the user volume is
/// within EPSILON of 1.0 (S-055 R39/R40).
const EPSILON: f32 = 1e-4;

/// The playback state C guards with `playback_mutex` (the fields
/// `on_audio_playback` / `do_stream_write` touch under it). The Rust port
/// keeps them behind the monitor's `Mutex` — the same critical section, with
/// the guard owning the borrow instead of a pthread mutex.
struct Playback {
    /// C `stream` (NULL until the playback stream is created).
    stream: Option<NonNull<ffi::PaStream>>,
    /// C `attr` — the buffer attributes (tlength = 25 ms of the spec).
    attr: ffi::PaBufferAttr,
    /// C `packets` — accepted packets only (S-055 §7.4).
    packets: u32,
    /// C `frames` — accepted frames (S-055 §7.4).
    frames: u64,
    /// C `new_data` — the pending-data byte queue (the S-005 deque; the std
    /// `VecDeque` is the same plain byte queue for the operations used —
    /// push_back / pop_front / size).
    pending: VecDeque<u8>,
    /// C `resampler` — the engine seam (created from the engine factory,
    /// S-055 R37 step 8; the numerics are S-044/P2-06.2's, not this crate's).
    resampler: Option<Box<dyn Resampler>>,
}

/// C `struct audio_monitor` (pulseaudio-output.c). The fields the playback
/// path guards live in [`Playback`]; the rest (source/device/format/...) are
/// set at init and read at the lifecycle/playback boundaries, as in C.
pub struct PulseMonitor {
    /// The registry id (C uses the heap pointer as the identity).
    id: usize,
    /// C `source` — the owning source (`None` only for the pre-init local
    /// struct; C's zero-init is NULL and the free routine checks it).
    source: Option<NonNull<SourceState>>,
    /// C `device` — the resolved monitoring device name.
    device: Option<String>,
    /// C `speakers`.
    speakers: SpeakerLayout,
    /// C `format` — the sink's sample format. `PA_SAMPLE_INVALID` marks the
    /// sink-query error path (S-055 R37 step 5); the C zero-init is
    /// `PA_SAMPLE_U8` (0) — mirrored (the sink query always sets the format
    /// before it is read).
    format: ffi::PaSampleFormat,
    /// C `samples_per_sec`.
    samples_per_sec: u32,
    /// C `bytes_per_frame` (`pa_frame_size` of the spec).
    bytes_per_frame: u32,
    /// C `channels`.
    channels: u8,
    /// C `ignore` — the feedback-loop "ignore" mode (S-055 R37 step 2): no
    /// stream, no callbacks.
    ignore: bool,
    /// **D-2 fix**: whether `wrapper::init()` ran for this monitor — the free
    /// routine only unrefs what was initialized (the C unrefs unconditionally,
    /// wrapping the counter when create fails before init).
    initialized: bool,
    /// C `playback_mutex` — the per-monitor playback lock (R39 trylock).
    playback: Mutex<Playback>,
}

impl PulseMonitor {
    /// The C `{0}`-initialised local monitor struct (create/reset build one
    /// before init).
    fn empty() -> Self {
        Self {
            id: 0,
            source: None,
            device: None,
            speakers: SpeakerLayout::Unknown,
            format: ffi::PA_SAMPLE_U8,
            samples_per_sec: 0,
            bytes_per_frame: 0,
            channels: 0,
            ignore: false,
            initialized: false,
            playback: Mutex::new(Playback {
                stream: None,
                attr: ffi::PaBufferAttr::default(),
                packets: 0,
                frames: 0,
                pending: VecDeque::new(),
                resampler: None,
            }),
        }
    }
}

/// The source-driven lifecycle (the C `audio_monitor_*` trio) — the inherent
/// impl of [`PulseBackend`] (defined in `lib.rs`); the `MonitorBackend` impl
/// there is the contract surface.
impl crate::PulseBackend {
    /// C `audio_monitor_create` (S-055 R36): init in a local struct; on
    /// failure run the free routine (D-2: it only unrefs what init
    /// initialized) and return `None` — nothing registered. On success
    /// register with the engine mirror and, unless ignore mode, add the
    /// source's capture callback.
    ///
    /// The monitor is **heap-allocated** (C: `bmemdup(&monitor, ...)`): the
    /// source holds a back-pointer to it (the capture-callback param), and a
    /// stack value would move to the caller — staling that pointer. The Box's
    /// heap address is stable across the move, so the back-pointer stays valid
    /// (the C ownership model: the monitor outlives its registration).
    pub fn create(source: &mut SourceState) -> Option<Box<PulseMonitor>> {
        let mut monitor = Box::new(PulseMonitor::empty());
        if !monitor_init(&mut monitor, source) {
            monitor_free(&mut monitor);
            return None;
        }
        monitor.id = engine::register_monitor();
        monitor_init_final(&mut monitor, source);
        Some(monitor)
    }

    /// C `audio_monitor_reset` (S-055 R44, D-3): run the free routine on the
    /// existing monitor, then initialise a fresh struct for the same source;
    /// on success replace it and re-add the capture callback; on failure free
    /// the fresh struct and leave the old one **inert** (all owned state
    /// cleared — the D-3 fix; the C leaves dangling pointers and a later
    /// destroy double-frees them).
    pub fn reset(monitor: &mut PulseMonitor, source: &mut SourceState) {
        monitor_free(monitor);
        let mut fresh = PulseMonitor::empty();
        // C: holds the monitor's playback mutex across the re-init.
        let guard = monitor.playback.lock().expect("playback mutex poisoned");
        let ok = monitor_init(&mut fresh, source);
        drop(guard);
        if ok {
            // C's identity is the heap pointer (`*monitor = new_monitor` keeps
            // the same address, so the registry entry survives); the port's
            // registry key is `id` — preserve it across the re-init (the fresh
            // struct's id is 0).
            let id = monitor.id;
            *monitor = fresh;
            monitor.id = id;
            monitor_init_final(monitor, source);
        } else {
            monitor_free(&mut fresh);
        }
    }

    /// C `audio_monitor_destroy` (S-055 R43): `None` is a no-op; otherwise run
    /// the free routine + erase from the engine registry. (C frees the heap
    /// struct; the Rust caller owns the value — the trait's `destroy` takes
    /// `Option<&mut Monitor>`.)
    pub fn destroy(monitor: Option<&mut PulseMonitor>) {
        let Some(monitor) = monitor else {
            return;
        };
        monitor_free(monitor);
        engine::unregister_monitor(monitor.id);
    }
}

/// C `audio_monitor_init` (S-055 R37): the init steps in order; each failure
/// is `false`. The caller runs the free routine on failure (D-2: the free only
/// unrefs what this init initialized).
fn monitor_init(monitor: &mut PulseMonitor, source: &SourceState) -> bool {
    // C: `monitor->source = source` — the first line, before any failure path
    // (the free routine's Q-3 removal needs it).
    monitor.source = Some(NonNull::from(source));

    // R37 step 1: no monitoring device → fail (before `pulseaudio_init`;
    // D-2: the caller's free must not unref — `initialized` stays false).
    let Some(id) = engine::monitoring_device_id() else {
        return false;
    };

    // R37 step 2: the feedback-loop check — a do-not-self-monitor source whose
    // own device setting is the monitoring device's `.monitor` is created in
    // ignore mode (no stream, no callbacks, no pulse init).
    if source.do_not_self_monitor() {
        let s_dev_id = source.settings_device_id();
        if wrapper::devices_match(s_dev_id, Some(&id)) {
            monitor.ignore = true;
            // C logs the source's setting (the match implies it is present).
            log::log(
                Level::Info,
                format_args!("Prevented feedback-loop in '{}'", s_dev_id.unwrap_or("")),
            );
            return true;
        }
    }

    // R37 step 3: init the wrapper; resolve the device ("default" through the
    // server's default sink). The C's `if (!monitor->device)` check guards
    // only allocation failure (bstrdup/bzalloc NULL) — Rust allocation panics
    // instead, so there is nothing to check.
    wrapper::init();
    monitor.initialized = true;
    monitor.device = Some(if id == "default" {
        wrapper::get_default_id()
    } else {
        id
    });

    // R37 step 4: server info (the callback logs "Server name: '<name> <version>'").
    if !wrapper::get_server_info(Some(server_info_cb), std::ptr::null_mut()) {
        log::log(Level::Error, format_args!("Unable to get server info !"));
        return false;
    }

    // R37 step 5: sink info by name (the callback negotiates the format).
    let device = monitor
        .device
        .clone()
        .expect("device is set before the queries");
    // The ud pointer is this monitor's address; the query runs synchronously
    // inside the wrapper call (the callback completes within it), so no other
    // reference to the monitor exists during the callback.
    let ud = std::ptr::from_mut(&mut *monitor).cast::<c_void>();
    if !wrapper::get_sink_info(Some(sink_info_cb), &device, ud) {
        log::log(Level::Error, format_args!("Unable to get sink info !"));
        return false;
    }
    if monitor.format == ffi::PA_SAMPLE_INVALID {
        log::log(
            Level::Error,
            format_args!("An error occurred while getting the source info!"),
        );
        return false;
    }

    // R37 steps 6/7: the sample spec from the negotiated sink format/rate/
    // channels (the fallbacks already happened in the callback).
    let spec = ffi::PaSampleSpec {
        format: monitor.format,
        rate: monitor.samples_per_sec,
        channels: monitor.channels,
    };
    // SAFETY: `spec` is a local, live for the call.
    if unsafe { ffi::pa_sample_spec_valid(&spec) } == 0 {
        log::log(Level::Error, format_args!("Sample spec is not valid"));
        return false;
    }

    // R37 step 8: the resampler (engine FLOAT_PLANAR → the sink's native
    // format). The factory is the engine seam (no factory → the C's failure).
    let (output_rate, output_speakers) = engine::output_info();
    let from = ResampleInfo {
        samples_per_sec: output_rate,
        format: AudioFormat::FloatPlanar,
        speakers: output_speakers,
    };
    let to = ResampleInfo {
        samples_per_sec: monitor.samples_per_sec,
        format: to_obs_audio_format(monitor.format),
        speakers: channels_to_obs_speakers(monitor.channels),
    };
    match engine::create_resampler(&to, &from) {
        Some(resampler) => {
            monitor
                .playback
                .lock()
                .expect("playback mutex poisoned")
                .resampler = Some(resampler)
        }
        None => {
            // C: blog(LOG_WARNING, "%s: %s", __FUNCTION__, "Failed to create resampler")
            log::log(
                Level::Warning,
                format_args!("audio_monitor_init: Failed to create resampler"),
            );
            return false;
        }
    }

    // R37 step 9: the stream, the buffer attributes and the connect.
    monitor.speakers = channels_to_obs_speakers(spec.channels);
    // SAFETY: `spec` passed `pa_sample_spec_valid` above — `pa_frame_size`
    // asserts a valid spec (the C checks validity first, same order).
    monitor.bytes_per_frame = unsafe { ffi::pa_frame_size(&spec) } as u32;
    let channel_map = channel_map(monitor.speakers);
    let mut pb = monitor.playback.lock().expect("playback mutex poisoned");
    pb.stream = wrapper::stream_new(source.name(), &spec, &channel_map);
    if pb.stream.is_none() {
        log::log(Level::Error, format_args!("Unable to create stream"));
        return false;
    }
    // SAFETY: `spec` passed `pa_sample_spec_valid` above; `pa_usec_to_bytes`
    // is a pure helper (no side effects) — the C uses the same call for the
    // 25 ms tlength.
    let tlength = unsafe { ffi::pa_usec_to_bytes(25000, &spec) } as u32;
    pb.attr = ffi::PaBufferAttr {
        fragsize: u32::MAX,
        maxlength: u32::MAX,
        minreq: u32::MAX,
        prebuf: u32::MAX,
        // C: `pa_usec_to_bytes(25000, &spec)` — the real libpulse truncates
        // the frame count before multiplying by the frame size (the S-055 R37
        // formula is an approximation of it).
        tlength,
    };
    let flags = ffi::PA_STREAM_INTERPOLATE_TIMING
        | ffi::PA_STREAM_AUTO_TIMING_UPDATE
        | ffi::PA_STREAM_START_CORKED;
    let connected = wrapper::connect_playback(
        pb.stream.expect("stream is set above"),
        monitor.device.as_deref().expect("device is set above"),
        &pb.attr,
        flags,
    );
    if !connected {
        // C: stop playback first (logs "Stopped Monitoring" + the counters),
        // then the error. The teardown runs with NO playback lock held —
        // the same inversion [`monitor_free`] avoids: drop the guard before
        // it (the counters/log re-lock happens inside).
        let stream = pb.stream.take();
        drop(pb);
        if let Some(stream) = stream {
            stop_playback_monitor(monitor, stream);
        }
        log::log(Level::Error, format_args!("Unable to connect to stream"));
        return false;
    }

    log::log(
        Level::Info,
        format_args!(
            "Started Monitoring in '{}'",
            monitor.device.as_deref().expect("device is set above")
        ),
    );
    true
}

/// C `audio_monitor_init_final` — add the capture callback unless ignore mode.
fn monitor_init_final(monitor: &mut PulseMonitor, source: &mut SourceState) {
    if !monitor.ignore {
        source.add_audio_capture_callback(monitor);
    }
}

/// C `audio_monitor_free` (S-055 R38): the free routine used by create-failure,
/// reset and destroy. In ignore mode it does nothing.
fn monitor_free(monitor: &mut PulseMonitor) {
    if monitor.ignore {
        return;
    }
    // C: `if (monitor->source) obs_source_remove_audio_capture_callback(...)`
    // — unconditional (Q-3: even for a monitor that never added one).
    if let Some(mut source) = monitor.source {
        // SAFETY: the source outlives the monitor (the `source` module's
        // lifetime invariant); no other reference to it is live during this
        // synchronous call.
        unsafe { source.as_mut() }.remove_audio_capture_callback();
    }
    // C: audio_resampler_destroy + deque_free, then stop playback if a
    // stream exists. The port takes the stream (and clears the resampler/
    // queue) under the playback lock — the take is what serializes the free
    // against `on_audio_playback`'s try-lock (the race the port's lock
    // fixes) — then DROPS the lock before the teardown: C's
    // `pulseaudio_stop_playback` takes no playback lock, and holding it
    // across the mainloop-locking teardown would invert
    // [`do_stream_write`]'s mainloop → playback ordering (an AB-BA deadlock
    // the moment the playback path runs on its own thread — P4-05).
    let stream = {
        let mut pb = monitor.playback.lock().expect("playback mutex poisoned");
        pb.resampler = None;
        pb.pending.clear();
        pb.stream.take()
    };
    // C: `if (monitor->stream) pulseaudio_stop_playback(monitor)` — the log
    // + the counter reset run under a brief re-lock (see
    // [`stop_playback_monitor`]); a streamless free never reaches them (as
    // in C).
    if let Some(stream) = stream {
        stop_playback_monitor(monitor, stream);
    }
    // D-2 fix: only unref what init initialized (the C unrefs unconditionally
    // — the create-before-init failure wraps the counter).
    if monitor.initialized {
        wrapper::unref();
        monitor.initialized = false;
    }
    // C: bfree(monitor->device).
    monitor.device = None;
}

/// The lock-discipline probe for the tests (not part of the backend
/// contract — `#[doc(hidden)]`): whether the monitor's playback lock is
/// currently **free**. The free routine's stream teardown must run with the
/// lock DROPPED (C's `pulseaudio_stop_playback` takes no playback lock;
/// holding it across the mainloop-locking teardown would invert
/// [`do_stream_write`]'s mainloop → playback ordering — see
/// [`monitor_free`]); the fake server's disconnect hook
/// (`tests/common/pafake.rs`) probes this from inside `pa_stream_disconnect`
/// to pin the discipline (the `free_teardown_runs_with_playback_lock_dropped`
/// test).
#[doc(hidden)]
pub fn playback_lock_free(monitor: &PulseMonitor) -> bool {
    monitor.playback.try_lock().is_ok()
}

/// C `pulseaudio_server_info` — logs the server name/version (S-055 R37
/// step 4).
unsafe extern "C" fn server_info_cb(
    _c: *mut ffi::PaContext,
    i: *const ffi::PaServerInfo,
    _ud: *mut c_void,
) {
    // SAFETY: `i` is the server info libpulse just delivered (the query runs
    // synchronously inside the wrapper call).
    let info = unsafe { &*i };
    log::log(
        Level::Info,
        format_args!(
            "Server name: '{} {}'",
            cstr_or_null(info.server_name),
            cstr_or_null(info.server_version)
        ),
    );
    wrapper::mainloop::signal(0);
}

/// C `pulseaudio_sink_info` — the sink-query callback: negotiates the format
/// (S-055 R37 steps 5/6) into the monitor. `eol < 0` marks the format invalid
/// (the unknown-sink error); `eol > 0` is the terminating call.
unsafe extern "C" fn sink_info_cb(
    _c: *mut ffi::PaContext,
    i: *const ffi::PaSinkInfo,
    eol: c_int,
    ud: *mut c_void,
) {
    // SAFETY: `ud` is the monitor's address (passed by `monitor_init`; the
    // query runs synchronously inside the wrapper call, so the monitor is
    // alive and not otherwise borrowed).
    let monitor = unsafe { &mut *(ud.cast::<PulseMonitor>()) };
    if eol < 0 {
        // C: an error occurred (unknown sink) — mark the format invalid.
        monitor.format = ffi::PA_SAMPLE_INVALID;
    } else if eol == 0 {
        // SAFETY: `i` is the sink info libpulse just delivered.
        let spec = unsafe { (*i).sample_spec };
        let sink_format = format_name(spec.format);
        log::log(
            Level::Info,
            format_args!(
                "Audio format: {sink_format}, {} Hz, {} channels",
                spec.rate, spec.channels
            ),
        );
        let mut format = spec.format;
        if to_obs_audio_format(format) == AudioFormat::Unknown {
            format = ffi::PA_SAMPLE_FLOAT32LE;
            // Q-6: the C's missing space after the comma is part of the vector
            // text ("not supported by OBS,using ...").
            log::log(
                Level::Info,
                format_args!(
                    "Sample format {sink_format} not supported by OBS,using {} instead for recording",
                    format_name(format)
                ),
            );
        }
        let mut channels = spec.channels;
        if channels_to_obs_speakers(channels) == SpeakerLayout::Unknown {
            // D-4: the C prints the counts with %c (raw control characters,
            // e.g. \x07/\x02 for 7→2); the port prints the numbers — the
            // documented deviation (S-055 §8: "Required: print the numbers").
            // The C assigns the fallback (2) before logging; same output.
            log::log(
                Level::Info,
                format_args!(
                    "{orig} channels not supported by OBS,using 2 instead for recording",
                    orig = spec.channels
                ),
            );
            channels = 2;
        }
        monitor.format = format;
        monitor.samples_per_sec = spec.rate;
        monitor.channels = channels;
    }
    wrapper::mainloop::signal(0);
}

/// C `pulseaudio_stop_playback` (S-055 R42): disconnect, clear the write
/// callback, unref the stream. The mainloop-locked teardown runs with NO
/// playback lock held — C's `pulseaudio_stop_playback` takes no playback
/// lock, and holding it across this would invert [`do_stream_write`]'s
/// mainloop → playback ordering (an AB-BA deadlock the moment the playback
/// path runs on its own thread). Callers take the stream out of the guarded
/// state under the lock first — that take is what serializes the free
/// against `on_audio_playback`'s try-lock.
fn stop_playback(stream: NonNull<ffi::PaStream>) {
    // C: disconnect under the mainloop lock.
    wrapper::mainloop::lock();
    // SAFETY: `stream` is the live stream (monitor-owned; taken by the
    // caller under the playback lock).
    unsafe { ffi::pa_stream_disconnect(stream.as_ptr()) };
    wrapper::mainloop::unlock();
    // C: remove the write callback "to ensure we no longer try to do
    // anything with this stream object".
    wrapper::write_callback(stream, None, std::ptr::null_mut());
    // C: unref under the mainloop lock ("PA will free it when it can").
    wrapper::mainloop::lock();
    // SAFETY: `stream` is live; unref drops the last reference.
    unsafe { ffi::pa_stream_unref(stream.as_ptr()) };
    wrapper::mainloop::unlock();
}

/// C's tail of `pulseaudio_stop_playback`: the "Stopped Monitoring" log +
/// the packet/frame counters, then the reset. With the playback lock held
/// (a brief re-lock after [`stop_playback`]).
fn stop_playback_counters(pb: &mut Playback, device: Option<&str>) {
    log::log(
        Level::Info,
        format_args!("Stopped Monitoring in '{}'", device.unwrap_or("(null)")),
    );
    log::log(
        Level::Info,
        format_args!("Got {} packets with {} frames", pb.packets, pb.frames),
    );
    pb.packets = 0;
    pb.frames = 0;
}

/// The C `pulseaudio_stop_playback` call from the monitor side (the free
/// routine + the init connect-failure path): the stream is already taken
/// (under the playback lock, which is DROPPED on entry — see
/// [`stop_playback`]); run the lock-free teardown, then re-lock briefly for
/// the counters/log tail.
fn stop_playback_monitor(monitor: &mut PulseMonitor, stream: NonNull<ffi::PaStream>) {
    stop_playback(stream);
    let mut pb = monitor.playback.lock().expect("playback mutex poisoned");
    stop_playback_counters(&mut pb, monitor.device.as_deref());
}

/// C `on_audio_playback` (S-055 R39/R40): the source's capture callback —
/// resample, volume-scale, queue, then run the stream write. `muted` is
/// ignored (the monitor plays regardless of source mute — S-055 R39).
pub(crate) fn on_audio_playback(
    monitor: &mut PulseMonitor,
    source: &SourceState,
    audio: &AudioInput<'_>,
    muted: bool,
) {
    let _ = muted; // C: UNUSED_PARAMETER(muted)
    // C: try-lock the monitor's mutex; return if busy — the ONLY early exit
    // (every other path below reaches the stream write, as C's does).
    let Ok(mut pb) = monitor.playback.try_lock() else {
        return;
    };
    // C: the skip paths `goto unlock` — and the `unlock:` label falls
    // through to `do_stream_write(param)`: C runs the stream write on every
    // path after the try-lock succeeded (S-055 R39: "Unlock, then run the
    // stream write (R41)" — a single exit). Queued data therefore keeps its
    // drain/uncork retry on skipped packets: a transient begin_write failure
    // or a cancelled larger offer parks the queue at/above tlength, and with
    // the source deactivated (refs 0) C still plays the queued audio.
    // C: skip data while the source has no active references; then resample
    // the planar float input to the target format (failure: skip) — both
    // are `goto unlock` paths in C (the stream write below still runs).
    // (After a successful init the resampler is always present.)
    if source.activate_refs() != 0
        && let Some(resampler) = pb.resampler.as_mut()
        && let Ok(outcome) = resampler.resample(audio.planes, audio.frames)
    {
        // C: `audio_resampler_resample` succeeded — queue the packet.
        let frames = outcome.frames;
        let bytes = monitor.bytes_per_frame as usize * frames as usize;
        // C: `resample_data[0]` is the interleaved target buffer; the C
        // scales it in place, the port scales the copy it queues —
        // observably identical (the resampler's buffer is reused by the next
        // call).
        let mut data = outcome.planes[0][..bytes].to_vec();
        // C: scale unless the volume is within EPSILON of 1.0.
        let vol = source.user_volume();
        if scales_volume(vol) {
            process_volume(monitor.format, &mut data, vol);
        }
        // C: deque_push_back + the counters (accepted packets only — §7.4).
        pb.pending.extend(data.iter().copied());
        pb.packets += 1;
        pb.frames += u64::from(frames);
    }
    drop(pb);
    // C: run the stream write after the unlock — the single exit (the skip
    // paths included).
    do_stream_write(monitor);
}

/// The C `!close_float(vol, 1.0f, EPSILON)` gate: scale when the volume is
/// **not** within EPSILON of 1.0.
fn scales_volume(vol: f32) -> bool {
    (vol - 1.0).abs() > EPSILON
}

/// C `do_stream_write` (S-055 R41): the stream write under the mainloop lock +
/// the monitor mutex.
fn do_stream_write(monitor: &mut PulseMonitor) {
    // C: pulseaudio_lock() + pthread_mutex_lock(&playback_mutex).
    wrapper::mainloop::lock();
    let mut pb = monitor.playback.lock().expect("playback mutex poisoned");
    write_locked(&mut pb);
    drop(pb);
    wrapper::mainloop::unlock();
}

/// The C body of `do_stream_write` (the `goto finish` paths are plain returns
/// here; the locks are held by the caller).
fn write_locked(pb: &mut Playback) {
    let Some(stream) = pb.stream else {
        return; // reachable while a free is in flight — the free routine took the stream under the lock; the intended no-op for that window
    };
    // (1) If the internal buffer grew past 2 × tlength, grow the stream's
    // buffer to match (C: all attrs but tlength → (uint32_t)-1, tlength → the
    // pending size). The C multiplies in uint32 (wraps past 4 GiB); the port
    // uses usize — the vectors never come close.
    if pb.pending.len() > pb.attr.tlength as usize * 2 {
        pb.attr.fragsize = u32::MAX;
        pb.attr.maxlength = u32::MAX;
        pb.attr.minreq = u32::MAX;
        pb.attr.prebuf = u32::MAX;
        pb.attr.tlength = pb.pending.len() as u32;
        // C: pa_stream_set_buffer_attr(stream, &attr, NULL, NULL) — async, no
        // callback.
        // SAFETY: `stream` is the live stream (monitor-owned); `attr` is live.
        unsafe {
            ffi::pa_stream_set_buffer_attr(stream.as_ptr(), &pb.attr, None, std::ptr::null_mut())
        };
    }
    // (2) Buffer up enough data before playing: uncork at tlength, else keep
    // the data queued.
    // SAFETY: `stream` is the live stream.
    if unsafe { ffi::pa_stream_is_corked(stream.as_ptr()) } != 0 {
        if pb.pending.len() >= pb.attr.tlength as usize {
            // SAFETY: `stream` is the live stream; 0 = uncork.
            unsafe { ffi::pa_stream_cork(stream.as_ptr(), 0, None, std::ptr::null_mut()) };
        } else {
            return; // C: goto finish — the data stays queued
        }
    }
    // (3) Write loop: begin_write offers a chunk; a larger offer cancels
    // (wait for more data); otherwise pop the offered bytes and write them
    // (a smaller offer produces several writes).
    while !pb.pending.is_empty() {
        let mut nbytes = pb.pending.len();
        let mut buf: *mut c_void = std::ptr::null_mut();
        // SAFETY: `stream` is the live stream; `buf`/`nbytes` are the out
        // params of the C signature.
        if unsafe { ffi::pa_stream_begin_write(stream.as_ptr(), &mut buf, &mut nbytes) } != 0 {
            return; // C: goto finish
        }
        // PA may request more data than we hold: cancel and wait.
        if nbytes > pb.pending.len() {
            // SAFETY: `stream` is the live stream.
            unsafe { ffi::pa_stream_cancel_write(stream.as_ptr()) };
            return;
        }
        // C: deque_pop_front(&new_data, buffer, bytesToFill).
        for (i, byte) in pb.pending.drain(..nbytes).enumerate() {
            // SAFETY: `buf` points into the PA-provided write buffer, which
            // holds at least `nbytes` bytes (begin_write's contract); `i`
            // ranges over the drained bytes.
            unsafe { *buf.cast::<u8>().add(i) = byte };
        }
        // C: pa_stream_write(stream, buffer, n, NULL, 0, PA_SEEK_RELATIVE).
        // SAFETY: `buf`/`nbytes` as above; the free callback/offset/mode as in C.
        unsafe {
            ffi::pa_stream_write(stream.as_ptr(), buf, nbytes, None, 0, ffi::PA_SEEK_RELATIVE)
        };
    }
}

// ------------------------------------------------------------- negotiation

/// C `pulseaudio_channels_to_obs_speakers`: the sink channel count → the OBS
/// speaker layout (0, 7 and > 8 → Unknown — the "channels not supported"
/// fallback).
fn channels_to_obs_speakers(channels: u8) -> SpeakerLayout {
    match channels {
        1 => SpeakerLayout::Mono,
        2 => SpeakerLayout::Stereo,
        3 => SpeakerLayout::Point21,
        4 => SpeakerLayout::Point40,
        5 => SpeakerLayout::Point41,
        6 => SpeakerLayout::Point51,
        8 => SpeakerLayout::Point71,
        _ => SpeakerLayout::Unknown,
    }
}

/// C `pulseaudio_to_obs_audio_format`: the pa format → the OBS audio format
/// (only U8/S16LE/S32LE/FLOAT32LE are native; anything else → Unknown — the
/// "sample format not supported" fallback).
fn to_obs_audio_format(format: ffi::PaSampleFormat) -> AudioFormat {
    match format {
        ffi::PA_SAMPLE_U8 => AudioFormat::U8Bit,
        ffi::PA_SAMPLE_S16LE => AudioFormat::Bit16,
        ffi::PA_SAMPLE_S32LE => AudioFormat::Bit32,
        ffi::PA_SAMPLE_FLOAT32LE => AudioFormat::Float,
        _ => AudioFormat::Unknown,
    }
}

/// C `pulseaudio_channel_map` (S-055 §7.5): the channel map for a speaker
/// layout. The positions start as FL, FR, FC, LFE, RL, RR, SL, SR for all
/// layouts, with the per-layout overrides; the C leaves `map[8..]`
/// uninitialised (stack garbage — never read: channels ≤ 8). The port fills
/// them with FRONT_LEFT (harmless, deterministic).
fn channel_map(layout: SpeakerLayout) -> ffi::PaChannelMap {
    let mut map = [ffi::PA_CHANNEL_POSITION_FRONT_LEFT; ffi::PA_CHANNELS_MAX];
    map[1] = ffi::PA_CHANNEL_POSITION_FRONT_RIGHT;
    map[2] = ffi::PA_CHANNEL_POSITION_FRONT_CENTER;
    map[3] = ffi::PA_CHANNEL_POSITION_LFE;
    map[4] = ffi::PA_CHANNEL_POSITION_REAR_LEFT;
    map[5] = ffi::PA_CHANNEL_POSITION_REAR_RIGHT;
    map[6] = ffi::PA_CHANNEL_POSITION_SIDE_LEFT;
    map[7] = ffi::PA_CHANNEL_POSITION_SIDE_RIGHT;
    let mut ret = ffi::PaChannelMap { channels: 0, map };
    match layout {
        SpeakerLayout::Mono => {
            ret.channels = 1;
            ret.map[0] = ffi::PA_CHANNEL_POSITION_MONO;
        }
        SpeakerLayout::Stereo => ret.channels = 2,
        SpeakerLayout::Point21 => {
            ret.channels = 3;
            ret.map[2] = ffi::PA_CHANNEL_POSITION_LFE;
        }
        SpeakerLayout::Point40 => {
            ret.channels = 4;
            ret.map[3] = ffi::PA_CHANNEL_POSITION_REAR_CENTER;
        }
        SpeakerLayout::Point41 => {
            ret.channels = 5;
            ret.map[4] = ffi::PA_CHANNEL_POSITION_REAR_CENTER;
        }
        SpeakerLayout::Point51 => ret.channels = 6,
        SpeakerLayout::Point71 => ret.channels = 8,
        SpeakerLayout::Unknown => ret.channels = 0,
    }
    ret
}

/// C `process_volume` (S-055 R40): scale the converted (interleaved) frames by
/// the source volume, per native format. The integer formats compute in float
/// and truncate toward zero, wrapping on overflow (the C's float→int
/// conversions; Rust's float→int casts saturate, so the wrap goes via a wider
/// integer). The sample formats are little-endian on the wire (S16LE/S32LE/
/// FLOAT32LE) — the C does native-width arithmetic, which is LE on every
/// supported target.
fn process_volume(format: ffi::PaSampleFormat, data: &mut [u8], vol: f32) {
    match format {
        ffi::PA_SAMPLE_U8 => {
            // C: *cur = ((int)*cur - 128) * vol + 128 — scales around the 128
            // midpoint.
            for byte in data.iter_mut() {
                let scaled = ((*byte as i32 - 128) as f32 * vol + 128.0) as i32;
                *byte = scaled as u8;
            }
        }
        ffi::PA_SAMPLE_S16LE => {
            for chunk in data.as_chunks_mut::<2>().0 {
                let sample = i16::from_le_bytes(*chunk) as f32;
                let scaled = (sample * vol) as i64 as i16;
                chunk.copy_from_slice(&scaled.to_le_bytes());
            }
        }
        ffi::PA_SAMPLE_S32LE => {
            for chunk in data.as_chunks_mut::<4>().0 {
                let sample = i32::from_le_bytes(*chunk) as f32;
                let scaled = (sample * vol) as i64 as i32;
                chunk.copy_from_slice(&scaled.to_le_bytes());
            }
        }
        ffi::PA_SAMPLE_FLOAT32LE => {
            for chunk in data.as_chunks_mut::<4>().0 {
                let sample = f32::from_le_bytes(*chunk);
                chunk.copy_from_slice(&(sample * vol).to_le_bytes());
            }
        }
        _ => {} // C: other formats untouched
    }
}

// ---------------------------------------------------------------- strings

/// A NUL-terminated C string as `String`; NULL renders as `(null)` (glibc's
/// `printf("%s", NULL)` — the C reference's log text for a NULL field).
pub(crate) fn cstr_or_null(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return "(null)".to_owned();
    }
    // SAFETY: `ptr` is a NUL-terminated C string owned by libpulse for the
    // duration of the callback.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

/// C `pa_sample_format_to_string` — the format name (`float32le`, `aLaw`,
/// `s24le`, ...); an invalid format renders as `(null)` (glibc parity).
fn format_name(format: ffi::PaSampleFormat) -> String {
    // SAFETY: the real libpulse function; returns a static string or NULL.
    let ptr = unsafe { ffi::pa_sample_format_to_string(format) };
    cstr_or_null(ptr)
}
// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    // -- S-055 §7.5: the channel maps -------------------------------------

    #[test]
    fn channel_map_per_layout() {
        use ffi::*;
        // The positions start as FL, FR, FC, LFE, RL, RR, SL, SR (the C's
        // default init) with the per-layout overrides.
        let mono = channel_map(SpeakerLayout::Mono);
        assert_eq!(mono.channels, 1);
        assert_eq!(mono.map[0], PA_CHANNEL_POSITION_MONO);

        let stereo = channel_map(SpeakerLayout::Stereo);
        assert_eq!(stereo.channels, 2);
        assert_eq!(stereo.map[0], PA_CHANNEL_POSITION_FRONT_LEFT);
        assert_eq!(stereo.map[1], PA_CHANNEL_POSITION_FRONT_RIGHT);
        // The C leaves the defaults in place (the vectors pin map3=LFE=7,
        // map4=RL=5 for the stereo stream).
        assert_eq!(stereo.map[3], PA_CHANNEL_POSITION_LFE);
        assert_eq!(stereo.map[4], PA_CHANNEL_POSITION_REAR_LEFT);

        let point21 = channel_map(SpeakerLayout::Point21);
        assert_eq!(point21.channels, 3);
        assert_eq!(point21.map[2], PA_CHANNEL_POSITION_LFE);

        let point40 = channel_map(SpeakerLayout::Point40);
        assert_eq!(point40.channels, 4);
        assert_eq!(point40.map[3], PA_CHANNEL_POSITION_REAR_CENTER);

        let point41 = channel_map(SpeakerLayout::Point41);
        assert_eq!(point41.channels, 5);
        assert_eq!(point41.map[4], PA_CHANNEL_POSITION_REAR_CENTER);

        let point51 = channel_map(SpeakerLayout::Point51);
        assert_eq!(point51.channels, 6);

        let point71 = channel_map(SpeakerLayout::Point71);
        assert_eq!(point71.channels, 8);

        assert_eq!(channel_map(SpeakerLayout::Unknown).channels, 0);
    }

    // -- S-055 R37 step 6: the channel/format negotiation -----------------

    #[test]
    fn channels_to_obs_speakers_mapping() {
        assert_eq!(channels_to_obs_speakers(1), SpeakerLayout::Mono);
        assert_eq!(channels_to_obs_speakers(2), SpeakerLayout::Stereo);
        assert_eq!(channels_to_obs_speakers(3), SpeakerLayout::Point21);
        assert_eq!(channels_to_obs_speakers(4), SpeakerLayout::Point40);
        assert_eq!(channels_to_obs_speakers(5), SpeakerLayout::Point41);
        assert_eq!(channels_to_obs_speakers(6), SpeakerLayout::Point51);
        assert_eq!(channels_to_obs_speakers(8), SpeakerLayout::Point71);
        // 0, 7 and > 8 are not OBS layouts (the D-4 fallback).
        assert_eq!(channels_to_obs_speakers(0), SpeakerLayout::Unknown);
        assert_eq!(channels_to_obs_speakers(7), SpeakerLayout::Unknown);
        assert_eq!(channels_to_obs_speakers(9), SpeakerLayout::Unknown);
    }

    #[test]
    fn to_obs_audio_format_mapping() {
        assert_eq!(to_obs_audio_format(ffi::PA_SAMPLE_U8), AudioFormat::U8Bit);
        assert_eq!(
            to_obs_audio_format(ffi::PA_SAMPLE_S16LE),
            AudioFormat::Bit16
        );
        assert_eq!(
            to_obs_audio_format(ffi::PA_SAMPLE_S32LE),
            AudioFormat::Bit32
        );
        assert_eq!(
            to_obs_audio_format(ffi::PA_SAMPLE_FLOAT32LE),
            AudioFormat::Float
        );
        // s24le/a-law/... are not supported by OBS (the float32 fallback).
        assert_eq!(to_obs_audio_format(9), AudioFormat::Unknown); // s24le
        assert_eq!(to_obs_audio_format(1), AudioFormat::Unknown); // a-law
        assert_eq!(
            to_obs_audio_format(ffi::PA_SAMPLE_INVALID),
            AudioFormat::Unknown
        );
    }

    // -- S-055 R39/R40: the volume gate + scaling --------------------------

    #[test]
    fn volume_gate_is_close_float() {
        // C: !close_float(vol, 1.0, EPSILON) — |vol - 1| <= 1e-4 skips.
        assert!(!scales_volume(1.0));
        assert!(!scales_volume(1.0000001)); // the vector's skip case
        // 0.9999 is f32-rounding-sensitive: the f32 difference is slightly
        // ABOVE 1e-4, so both the C (float arithmetic) and the port scale —
        // the boundary is not a vector case; the port matches C's arithmetic.
        assert!(scales_volume(0.9999));
        assert!(scales_volume(0.5));
        assert!(scales_volume(0.0));
        assert!(scales_volume(2.0));
    }

    #[test]
    fn process_volume_u8_scales_around_midpoint() {
        // The pulse_monitor_volume vector's u8 case (vol 0.5): the resampled
        // u8 values 143/159/175/191 -> 135/143/151/159 (truncation).
        let mut data = [143u8, 159, 175, 191];
        process_volume(ffi::PA_SAMPLE_U8, &mut data, 0.5);
        assert_eq!(data, [135, 143, 151, 159]);
        // vol 0.0 silences to the 128 midpoint.
        let mut data = [143u8, 159, 175, 191];
        process_volume(ffi::PA_SAMPLE_U8, &mut data, 0.0);
        assert_eq!(data, [128, 128, 128, 128]);
    }

    #[test]
    fn process_volume_int_formats_truncate_toward_zero() {
        // s16 (vol 0.5): 4095/8191/12287/16383 -> 2047/4095/6143/8191.
        let mut data = Vec::new();
        for v in [4095i16, 8191, 12287, 16383] {
            data.extend_from_slice(&v.to_le_bytes());
        }
        process_volume(ffi::PA_SAMPLE_S16LE, &mut data, 0.5);
        let out: Vec<i16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c))
            .collect();
        assert_eq!(out, [2047, 4095, 6143, 8191]);

        // s16 gain 2.0 wraps (no clipping): 20000 -> 40000 -> -25536.
        let mut data = 20000i16.to_le_bytes().to_vec();
        process_volume(ffi::PA_SAMPLE_S16LE, &mut data, 2.0);
        assert_eq!(i16::from_le_bytes([data[0], data[1]]), -25536);

        // s32 (vol 0.5): 268435456 -> 134217728.
        let mut data = 268435456i32.to_le_bytes().to_vec();
        process_volume(ffi::PA_SAMPLE_S32LE, &mut data, 0.5);
        assert_eq!(
            i32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            134217728
        );

        // float: 0.5 -> 0.25.
        let mut data = 0.5f32.to_le_bytes().to_vec();
        process_volume(ffi::PA_SAMPLE_FLOAT32LE, &mut data, 0.5);
        assert_eq!(
            f32::from_le_bytes([data[0], data[1], data[2], data[3]]),
            0.25
        );
    }

    #[test]
    fn process_volume_other_formats_untouched() {
        let mut data = [1u8, 2, 3, 4];
        process_volume(9, &mut data, 0.5); // s24le — not native
        assert_eq!(data, [1, 2, 3, 4]);
    }

    // -- the free routine's D-2/D-3 invariants (state-level) --------------

    #[test]
    fn free_routine_clears_owned_state() {
        // D-3: after the free routine the monitor holds no owned state —
        // a second free (the destroy-after-failed-reset path) is inert.
        let mut monitor = PulseMonitor::empty();
        // No source set (pre-init struct) and not initialized: the free must
        // not touch the wrapper (D-2) nor anything else.
        monitor_free(&mut monitor);
        assert!(!monitor.initialized);
        assert!(monitor.device.is_none());
        {
            let pb = monitor.playback.lock().unwrap();
            assert!(pb.stream.is_none());
            assert!(pb.resampler.is_none());
            assert!(pb.pending.is_empty());
        }
        // A second free is equally inert (destroy-after-failed-reset).
        monitor_free(&mut monitor);
    }
}
