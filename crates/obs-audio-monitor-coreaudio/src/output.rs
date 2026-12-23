//! Port of `coreaudio-output.c` (322 lines; S-065 §5.2–§5.4): the monitor
//! ([`CoreAudioMonitor`], C `struct audio_monitor`), its lifecycle
//! (create/reset/destroy), the init sequence (R24), the playback path
//! (R26), the buffer-completion callback (R28) and the pause callback
//! (R25). The queue bookkeeping itself is the portable
//! [`buffering`](crate::buffering) state machine; the AudioToolbox calls
//! live here.
//!
//! Reference quirks handled here (S-065 §5 / §6):
//!
//! - **Q-1** (no log on ignore mode): kept — the feedback-loop check logs
//!   nothing (R24 step 5).
//! - **Q-4** (the empty-string device-id check): kept — `None` **or the
//!   empty string** fails the init, silently (no "No device ID set" log —
//!   that is WASAPI's; R24 step 4).
//! - **Q-6** (the virtual-device list): kept verbatim
//!   ([`crate::device::VIRTUAL_DEVICE_SUBSTRINGS`]).
//! - **Q-8** (the `AudioStreamBasicDescription` log text): kept — the
//!   `AudioQueueNewOutput` failure line names the descriptor variable, not
//!   the call (`audio_monitor_init: AudioStreamBasicDescription failed:
//!   %d` — vectors compare it).
//! - **D-1** (`fill_buffer` failure → unbounded `new_data` growth): the
//!   port keeps the C's stop-and-continue shape but drops new audio after
//!   the failure ([`buffering`](crate::buffering) `enqueue_failed`) — the
//!   documented deviation the spec requires.
//! - **D-2** (reset races the playback/completion callbacks): the port
//!   serialises everything through the monitor's state mutex — the
//!   completion callback returns early when the queue is gone, and the
//!   lifecycle removes the source callbacks before tearing the queue down.
//!   After `reset` returns, the monitor is either fully re-initialised
//!   (callbacks attached) or inert (no queue, `active == false`); no
//!   callback runs on freed resources.
//! - **§2 / S-055 Q-3** (unconditional callback removal): the free routine
//!   removes **both** callbacks (capture + pause) even for a monitor that
//!   never added them — osx has no ignore guard on free (R29).
//!
//! Deviations forced by Rust (documented, behaviour-preserving):
//!
//! - C's `volatile bool active` is read lock-free in playback; the port
//!   reads it under the state mutex (the same value, a tighter ordering —
//!   no observable difference: `active` is only ever set at init's end).
//! - C's `pthread_mutex_init_value` + `pthread_mutex_init` pair (so a
//!   failed init can still safely destroy the mutex) is unnecessary —
//!   Rust's `Mutex` is always ready (Q-9's analogue).

use std::os::raw::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;

use obs_media_io::audio::get_audio_channels;
use obs_media_io::enums::{AudioFormat, ResampleInfo};
use obs_media_io::resampler::Resampler;

use crate::buffering::{self, QueueActions, QueueBuffering};
use crate::device;
use crate::engine;
use crate::enumerate;
use crate::ffi;
use crate::log;
use crate::source::SourceState;

/// The C `__FUNCTION__` name of the logged init call sites
/// (mac-helpers.h's `success` macro — `coreaudio-output.c`'s
/// `audio_monitor_init`).
const FUNC_INIT: &str = "audio_monitor_init";

/// C `true` as a `Boolean` (MacTypes.h `unsigned char`) — the
/// `immediate` argument of `AudioQueueStop` / `AudioQueueDispose`.
const TRUE: ffi::Boolean = 1;
/// C `false` as a `Boolean`.
const FALSE: ffi::Boolean = 0;

/// C `math-defs.h`: `EPSILON` 1e-4f; `close_float(f1, f2, eps)` is
/// `fabsf(f1 - f2) <= eps` — the volume scaling skips when the user volume
/// is within EPSILON of 1.0 (S-065-R26 / S-009).
const EPSILON: f32 = 1e-4;

/// C `close_float` (S-009).
fn close_float(f1: f32, f2: f32, eps: f32) -> bool {
    (f1 - f2).abs() <= eps
}

/// C `struct audio_monitor` (coreaudio-output.c). The mutex-guarded
/// fields (`queue`, `buffers`, the [`QueueBuffering`] state, the
/// resampler, `active`) live in [`Inner`] behind the one `pthread_mutex`
/// the C guards `empty_buffers` + `new_data` + `paused` + `wait_size`
/// with — widened to the whole queue state so the D-2 reset race cannot
/// reach a freed queue (documented deviation).
pub struct CoreAudioMonitor {
    /// The registry id (C uses the heap pointer as the identity).
    id: usize,
    /// C `source` — the owning source (C's zero-init is NULL; the free
    /// routine checks it).
    source: Option<NonNull<SourceState>>,
    /// C `ignore` — the feedback-loop "ignore" mode (R24 step 5): no
    /// queue, no callbacks.
    ignore: bool,
    /// C `channels` — the engine channel count (S-013-R07), set at init.
    channels: u32,
    /// The C `mutex`-guarded state (above).
    state: Mutex<Inner>,
}

/// The C monitor's mutex-guarded state — C `queue` + `buffers[3]` +
/// `empty_buffers` + `new_data` + `resampler` + `paused` + `wait_size` +
/// `active`.
struct Inner {
    /// C `queue` — the AudioQueue (`None` after free until the next init).
    queue: Option<ffi::AudioQueueRef>,
    /// C `buffers[3]` — the allocated AudioQueue buffers (the
    /// `empty_buffers` deque holds copies of the pointers; this array is
    /// the owner for `AudioQueueFreeBuffer`, as in C).
    buffers: [Option<ffi::AudioQueueBufferRef>; buffering::BUFFER_COUNT],
    /// C `empty_buffers` + `new_data` + `paused` + `wait_size` (the pure
    /// state machine — [`buffering`]).
    buffering: QueueBuffering,
    /// C `resampler` — the engine seam (planar → packed, same rate —
    /// R24 step 11).
    resampler: Option<Box<dyn Resampler>>,
    /// C `volatile bool active` (read under this mutex in the port — see
    /// the module docs).
    active: bool,
}

impl CoreAudioMonitor {
    /// The C `bzalloc`-zeroed monitor (create/reset build one before
    /// init; the Rust `Mutex`/`Vec` defaults are the zeroed state).
    fn empty() -> Self {
        Self {
            id: 0,
            source: None,
            ignore: false,
            channels: 0,
            state: Mutex::new(Inner {
                queue: None,
                buffers: [None; buffering::BUFFER_COUNT],
                buffering: QueueBuffering::new(0),
                resampler: None,
                active: false,
            }),
        }
    }
}

/// The source-driven lifecycle (the C `audio_monitor_*` trio) — the
/// inherent impl of [`CoreAudioBackend`](crate::CoreAudioBackend) (defined
/// in `lib.rs`); the `MonitorBackend` impl there is the contract surface.
impl crate::CoreAudioBackend {
    /// C `audio_monitor_create` (S-065-R30): `bzalloc` the monitor
    /// **directly on the heap** (the zeroed allocation serves as the
    /// "uninitialized" state for the failure path); on `init` failure run
    /// the free routine and return `None` — nothing registered. On
    /// success register with the engine mirror (the list push **before**
    /// `init_final` — §2), then `init_final` (both callbacks).
    ///
    /// The monitor is **heap-allocated** (C: `bzalloc`): the AudioQueue's
    /// user-data callback param and the source's callback params point
    /// back at it; a stack value would move to the caller — staling those
    /// pointers. The Box's heap address is stable.
    pub fn create(source: &mut SourceState) -> Option<Box<CoreAudioMonitor>> {
        let mut monitor = Box::new(CoreAudioMonitor::empty());
        if !monitor_init(&mut monitor, source) {
            monitor_free(&mut monitor);
            return None;
        }
        monitor.id = engine::register_monitor();
        monitor_init_final(&mut monitor, source);
        Some(monitor)
    }

    /// C `audio_monitor_reset` (S-065-R31): free + re-init for the same
    /// source; on success `init_final`. **D-2 deviation**: the reference
    /// races the playback callback here (no lock held across free+init —
    /// UB); the port serialises through the state mutex — the completion
    /// callback returns early once the queue is gone, and the source
    /// callbacks are removed before the teardown. On failure the monitor
    /// is left inert (no queue, no callbacks, `active == false` — C's
    /// zeroed state); `destroy` is safe on it.
    pub fn reset(monitor: &mut CoreAudioMonitor, source: &mut SourceState) {
        // C: `audio_monitor_free` (removes both callbacks, stops +
        // disposes the queue, frees the buffers, clears the deques) —
        // under the state mutex (D-2).
        monitor_free(monitor);
        // C: `memset(monitor, 0, …)` + `audio_monitor_init(monitor,
        // source)` — the port's init rebuilds the guarded state from the
        // engine inputs.
        if monitor_init(monitor, source) {
            monitor_init_final(monitor, source);
        }
    }

    /// C `audio_monitor_destroy` (S-065-R32): `None` is a no-op;
    /// otherwise the free routine + erase from the engine registry. (C
    /// frees the heap struct; the Rust caller owns the value — the
    /// trait's `destroy` takes `Option<&mut Monitor>`.)
    pub fn destroy(monitor: Option<&mut CoreAudioMonitor>) {
        let Some(monitor) = monitor else {
            return;
        };
        monitor_free(monitor);
        engine::unregister_monitor(monitor.id);
    }
}

/// C `audio_monitor_init` (S-065-R24): the init steps in order; each
/// failure is `false` (the caller runs the free routine). The log lines
/// are `mac-helpers.h`'s `success(stat, call)` warnings — no source-name
/// prefix (this backend's lines carry the `__FUNCTION__` name only).
fn monitor_init(monitor: &mut CoreAudioMonitor, source: &SourceState) -> bool {
    // C step 1: the engine output info → the channel count (S-013-R07 —
    // an unknown layout yields 0 channels; the ASBD then describes a
    // 0-channel format, as in C).
    let (rate, speakers) = engine::output_info();
    let channels = get_audio_channels(speakers);

    // C: `monitor->source = source` — the first line, before any failure
    // path (the free routine's unconditional removal needs it).
    monitor.source = Some(NonNull::from(source));
    monitor.channels = channels;
    // C: the reset's `memset(monitor, 0, …)` clears `ignore` before the
    // re-init — the port's counterpart: an ignore→normal re-init (the
    // source's device setting changed) must re-run the feedback check,
    // not inherit the stale `true` (which would skip `init_final`'s
    // callbacks and leave a running, silent queue).
    monitor.ignore = false;

    // The AudioQueue's user-data callback param — the monitor's stable
    // heap address (computed BEFORE the state lock: the cast needs the
    // &mut, the guard holds a borrow).
    let monitor_ptr = monitor as *mut CoreAudioMonitor as *mut c_void;

    let mut inner = monitor.state.lock().expect("monitor mutex poisoned");

    // C step 3: the buffer arithmetic (R24's formula) + the static
    // mutex init value (the port's `Mutex` is always ready — the Q-9
    // analogue; the C's `pthread_mutex_init_value` exists only so a
    // failed init can safely `pthread_mutex_destroy`).
    inner.buffering = QueueBuffering::new(device::buffer_size(channels, rate));

    // C step 4: the monitoring device id. Q-4: `!uid || !*uid` — NULL
    // **or the empty string** fails, with **no log** (WASAPI logs "No
    // device ID set"; CoreAudio does not).
    let Some(uid) = engine::monitoring_device_id().filter(|uid| !uid.is_empty()) else {
        return false;
    };

    // C step 5 (R24a): the feedback-loop check — a do-not-self-monitor
    // source whose own device setting matches the monitoring device is
    // created in ignore mode (no queue, no callbacks). **No log** (Q-1).
    if source.do_not_self_monitor()
        && let Some(s_dev_id) = source.settings_device_id()
        && enumerate::devices_match(Some(s_dev_id), Some(&uid))
    {
        drop(inner);
        monitor.ignore = true;
        return true;
    }

    // C step 6: the AudioQueue. Q-8: the failure log's `call` argument is
    // the descriptor variable name (`AudioStreamBasicDescription`), not a
    // call name — kept byte-exact (vectors compare it).
    let asbd = device::asbd(f64::from(rate), channels);
    let desc = ffi::AudioStreamBasicDescription::from_asbd(&asbd);
    let mut queue: ffi::AudioQueueRef = std::ptr::null_mut();
    // SAFETY: `desc` is valid storage; the callback is this module's
    // `buffer_audio`; the user data is the monitor's stable heap address
    // (the Box — the caller's invariant); the run-loop args are NULL and
    // the flags 0 (the C's); `queue` is valid out storage.
    let stat = unsafe {
        ffi::AudioQueueNewOutput(
            &desc,
            Some(buffer_audio),
            monitor_ptr,
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut queue,
        )
    };
    if stat != ffi::NO_ERR {
        log::warn(&log::failure_line(
            FUNC_INIT,
            "AudioStreamBasicDescription",
            stat,
        ));
        return false;
    }
    inner.queue = Some(queue);

    // C step 7: the current device (unless "default" — the system default
    // output is used implicitly).
    if uid != "default" {
        // SAFETY: `uid` is a live UTF-8 byte string of `uid.len()` bytes;
        // the allocator is NULL (the C's); the encoding is UTF-8.
        let cf_uid = unsafe {
            ffi::CFStringCreateWithBytes(
                std::ptr::null(),
                uid.as_ptr(),
                uid.len() as ffi::CFIndex,
                ffi::K_CF_STRING_ENCODING_UTF8,
                0,
            )
        };
        // SAFETY: `queue` is a live AudioQueue (just created); `cf_uid`
        // is a valid CFStringRef for the call; the size is
        // `sizeof(cf_uid)` — a pointer (the C passes the variable's
        // sizeof, 8 bytes on every supported target).
        let stat = unsafe {
            ffi::AudioQueueSetProperty(
                queue,
                ffi::K_AUDIO_QUEUE_PROPERTY_CURRENT_DEVICE,
                &cf_uid as *const ffi::CFStringRef as *const c_void,
                std::mem::size_of::<ffi::CFStringRef>() as u32,
            )
        };
        // SAFETY: `cf_uid` is a CF object owned by this call (created
        // above, one reference).
        unsafe { ffi::CFRelease(cf_uid) };
        if stat != ffi::NO_ERR {
            log::warn(&log::failure_line(FUNC_INIT, "set current device", stat));
            return false;
        }
    }

    // C step 8: the volume — 1.0 (the source volume is applied in
    // software at playback, R26).
    // SAFETY: `queue` is live.
    let stat = unsafe { ffi::AudioQueueSetParameter(queue, ffi::K_AUDIO_QUEUE_PARAM_VOLUME, 1.0) };
    if stat != ffi::NO_ERR {
        log::warn(&log::failure_line(FUNC_INIT, "set volume", stat));
        return false;
    }

    // C step 9: the three AudioQueue buffers, pushed into `empty_buffers`
    // as they are allocated.
    let buffer_size = inner.buffering.buffer_size();
    for i in 0..buffering::BUFFER_COUNT {
        let mut buffer: ffi::AudioQueueBufferRef = std::ptr::null_mut();
        // SAFETY: `queue` is live; `buffer` is valid out storage; the
        // size is the C's `(UInt32)monitor->buffer_size`.
        let stat = unsafe { ffi::AudioQueueAllocateBuffer(queue, buffer_size as u32, &mut buffer) };
        if stat != ffi::NO_ERR {
            log::warn(&log::failure_line(FUNC_INIT, "allocation of buffer", stat));
            return false;
        }
        inner.buffers[i] = Some(buffer);
        inner.buffering.push_empty_buffer(buffer as usize);
    }

    // C step 10: `pthread_mutex_init` — the port's `Mutex` is always
    // ready (the C's "Failed to init mutex" line has no port
    // counterpart; the failure is unreachable by construction).

    // C step 11: the resampler — **same rate and layout**, planar →
    // packed only (R24: CoreAudio does any rate conversion to the
    // hardware; unlike WASAPI there is no resample to the device rate).
    let from = ResampleInfo {
        samples_per_sec: rate,
        format: AudioFormat::FloatPlanar,
        speakers,
    };
    let to = ResampleInfo {
        samples_per_sec: rate,
        format: AudioFormat::Float,
        speakers,
    };
    match engine::create_resampler(&to, &from) {
        Some(resampler) => inner.resampler = Some(resampler),
        None => {
            log::warn(&log::plain_line(FUNC_INIT, "Failed to create resampler"));
            return false;
        }
    }

    // C step 12: start.
    // SAFETY: `queue` is live.
    let stat = unsafe { ffi::AudioQueueStart(queue, std::ptr::null()) };
    if stat != ffi::NO_ERR {
        log::warn(&log::failure_line(FUNC_INIT, "start", stat));
        return false;
    }

    // C step 13: `active = true`.
    inner.active = true;
    true
}

/// C `audio_monitor_init_final` (R30): ignore → nothing; else add
/// **both** callbacks (capture + pause — S-065 §5.2).
fn monitor_init_final(monitor: &mut CoreAudioMonitor, source: &mut SourceState) {
    if monitor.ignore {
        return;
    }
    source.add_capture_callback(monitor);
    source.add_pause_callback(monitor);
}

/// C `audio_monitor_free` (S-065-R29): the free routine used by the
/// create-failure, reset and destroy paths. **No ignore guard** (unlike
/// win32 R12 — osx runs its full teardown, each step no-oping on the
/// never-initialised monitor); the callback removals are unconditional
/// when a source is set (the S-065 §2 shape).
fn monitor_free(monitor: &mut CoreAudioMonitor) {
    // C: `if (monitor->source) { remove both callbacks }` — unconditional.
    if let Some(mut source) = monitor.source {
        // SAFETY: the source outlives the monitor (the `source` module's
        // lifetime invariant); no other reference to it is live during
        // this synchronous call.
        unsafe {
            source.as_mut().remove_capture_callback();
            source.as_mut().remove_pause_callback();
        }
    }
    let mut inner = monitor.state.lock().expect("monitor mutex poisoned");
    // C: `if (monitor->active) AudioQueueStop(queue, true)`.
    if inner.active
        && let Some(queue) = inner.queue
    {
        // SAFETY: `queue` is a live AudioQueue (the caller's invariant —
        // set only by a successful AudioQueueNewOutput).
        unsafe {
            let _ = ffi::AudioQueueStop(queue, TRUE);
        }
    }
    // C: `AudioQueueFreeBuffer` for each non-NULL `buffers[i]`.
    if let Some(queue) = inner.queue {
        for buffer in inner.buffers.iter().flatten() {
            // SAFETY: `buffer` is a live AudioQueueBuffer allocated from
            // this queue (the caller's invariant) and not yet freed.
            unsafe {
                let _ = ffi::AudioQueueFreeBuffer(queue, *buffer);
            }
        }
    }
    // C: the reset's `memset(monitor, 0, …)` clears `buffers[3]` after
    // `audio_monitor_free` — the port's counterpart: without it a failed
    // re-init leaves the OLD (freed) buffer tokens in `inner.buffers`
    // while `inner.queue` points at the NEW queue, and a later free would
    // call `AudioQueueFreeBuffer` on the wrong queue (UAF-class).
    for slot in inner.buffers.iter_mut() {
        *slot = None;
    }
    // C: `if (monitor->queue) AudioQueueDispose(queue, true)`.
    if let Some(queue) = inner.queue.take() {
        // SAFETY: `queue` is live (one reference, owned by the state).
        unsafe {
            let _ = ffi::AudioQueueDispose(queue, TRUE);
        }
    }
    inner.resampler = None;
    // C: `deque_free` both deques — the port rebuilds the state machine
    // at the same buffer size (the C's deques are free-able again after).
    let buffer_size = inner.buffering.buffer_size();
    inner.buffering = QueueBuffering::new(buffer_size);
    inner.active = false;
}

/// The R27 side effects: enqueue + start/pause/stop over the real
/// AudioQueue (the log lines included — `fill_buffer`'s `__FUNCTION__`
/// name, per mac-helpers.h's `success` shape).
struct EnqueueOps {
    queue: Option<ffi::AudioQueueRef>,
}

impl QueueActions for EnqueueOps {
    fn enqueue(&mut self, buffer: usize, data: &[u8]) -> Result<(), i32> {
        let Some(queue) = self.queue else {
            // Defensive: the completion path checks `queue` first; an
            // enqueue without one is a silent no-op (the C would crash —
            // the race D-2 removes).
            return Ok(());
        };
        // SAFETY: `buffer` is a live AudioQueueBuffer allocated from this
        // queue with exactly `data.len()` (= `buffer_size`) bytes of
        // storage (the caller — [`QueueBuffering::fill`] — drains exactly
        // `buffer_size` bytes); the monitor owns the buffer and frees it
        // only in `monitor_free`, under the same state mutex this action
        // runs under.
        unsafe {
            let buf = buffer as *mut ffi::AudioQueueBuffer;
            std::ptr::copy_nonoverlapping(data.as_ptr(), (*buf).m_audio_data, data.len());
            (*buf).m_audio_data_byte_size = data.len() as u32;
            let stat = ffi::AudioQueueEnqueueBuffer(queue, buf, 0, std::ptr::null());
            if stat != ffi::NO_ERR {
                // R27 line 1 (the `success` macro); the second line + the
                // stop are [`stop`](QueueActions::stop)'s.
                log::warn(&log::failure_line(
                    "fill_buffer",
                    "AudioQueueEnqueueBuffer",
                    stat,
                ));
                return Err(stat);
            }
        }
        Ok(())
    }

    fn start(&mut self) {
        if let Some(queue) = self.queue {
            // SAFETY: `queue` is live (the state's invariant).
            unsafe {
                let _ = ffi::AudioQueueStart(queue, std::ptr::null());
            }
        }
    }

    fn pause(&mut self) {
        if let Some(queue) = self.queue {
            // SAFETY: `queue` is live.
            unsafe {
                let _ = ffi::AudioQueuePause(queue);
            }
        }
    }

    fn stop(&mut self) {
        if let Some(queue) = self.queue {
            // R27 line 2 (the explicit blog), then the stop — the C's
            // order (the `success` line is `enqueue`'s).
            log::warn(&log::plain_line("fill_buffer", "Failed to enqueue buffer"));
            // SAFETY: `queue` is live.
            unsafe {
                let _ = ffi::AudioQueueStop(queue, FALSE);
            }
        }
    }
}

/// C `buffer_audio` (S-065-R28) — the AudioQueue completion callback: the
/// consumed buffer returns to `empty_buffers`, refill as many as possible,
/// pause on full starvation. `aq` is unused (the C's
/// `UNUSED_PARAMETER(aq)`).
///
/// SAFETY (the D-2 gate): `data` is the monitor's stable heap address
/// (passed to `AudioQueueNewOutput`); the monitor outlives the queue —
/// `monitor_free` disposes the queue **before** the monitor can be
/// dropped, and the state mutex serialises this callback against the
/// teardown: once the queue is gone the callback returns without touching
/// the (freed) buffers (the C would race here — UB; the port's early
/// return is the documented D-2 deviation).
unsafe extern "C" fn buffer_audio(
    data: *mut c_void,
    _aq: ffi::AudioQueueRef,
    buffer: ffi::AudioQueueBufferRef,
) {
    // SAFETY: see the fn docs — `data` is the live monitor pointer.
    let monitor = unsafe { &*(data as *const CoreAudioMonitor) };
    let mut inner = monitor.state.lock().expect("monitor mutex poisoned");
    if inner.queue.is_none() {
        return;
    }
    let mut ops = EnqueueOps { queue: inner.queue };
    inner.buffering.buffer_completed(buffer as usize, &mut ops);
}

/// C `on_audio_pause` (S-065-R25) — the audio-pause callback: discard the
/// queued monitor audio (`deque_free(&new_data)`); the queue keeps
/// draining its already-enqueued buffers.
///
/// SAFETY: see [`buffer_audio`] (the same monitor-pointer contract).
pub(crate) unsafe fn on_audio_pause(monitor: *const CoreAudioMonitor) {
    // SAFETY: `monitor` is the live monitor pointer the source's callback
    // registration holds (the `source` module's lifetime invariant).
    let monitor = unsafe { &*monitor };
    let mut inner = monitor.state.lock().expect("monitor mutex poisoned");
    inner.buffering.discard_new_data();
}

/// C `on_audio_playback` (S-065-R26) — the source's capture callback:
/// resample (planar → packed float), apply the volume, push into the
/// queue bookkeeping (which refills + unpauses as needed). `muted` is
/// ignored (the monitor plays regardless of source mute — S-065 §2).
///
/// SAFETY: see [`buffer_audio`] (the same monitor-pointer contract).
pub(crate) unsafe fn on_audio_playback(
    monitor: *const CoreAudioMonitor,
    source: &SourceState,
    audio: &crate::source::AudioInput<'_>,
    muted: bool,
) {
    let _ = muted; // C: UNUSED_PARAMETER(muted)
    // SAFETY: `monitor` is the live monitor pointer the source's callback
    // registration holds.
    let monitor = unsafe { &*monitor };
    let mut inner = monitor.state.lock().expect("monitor mutex poisoned");
    // C: `!active` → return; `activate_refs == 0` → return.
    if !inner.active {
        return;
    }
    if source.activate_refs() == 0 {
        return;
    }
    let channels = monitor.channels as usize;
    let Some(resampler) = inner.resampler.as_mut() else {
        return; // defensive — a successful init always has one
    };
    // C: resample (planar → packed float); failure → return, no log. The
    // `ts_offset` is ignored (no delay loop — S-065 §9 open question 3).
    let outcome = match resampler.resample(audio.planes, audio.frames) {
        Ok(outcome) => outcome,
        Err(_) => return,
    };
    // C: `resample_data[0]` — the packed float plane, as f32 samples.
    let sample_count = outcome.frames as usize * channels;
    let mut resample = vec![0f32; sample_count];
    for (dst, chunk) in resample
        .iter_mut()
        .zip(outcome.planes[0].as_chunks::<4>().0)
    {
        *dst = f32::from_ne_bytes(*chunk);
    }
    // C: the volume — scale unless within EPSILON of 1.0 (no clipping —
    // S-065-R26 / S-009 close_float).
    let vol = source.user_volume();
    if !close_float(vol, 1.0, EPSILON) {
        for sample in resample.iter_mut() {
            *sample *= vol;
        }
    }
    // C: `bytes = sizeof(float) * channels * resample_frames`; push into
    // `new_data` under the mutex (the refills + unpause are the
    // state machine's, R26).
    let bytes: Vec<u8> = resample
        .iter()
        .flat_map(|sample| sample.to_ne_bytes())
        .collect();
    let mut ops = EnqueueOps { queue: inner.queue };
    inner.buffering.push(&bytes, &mut ops);
}
