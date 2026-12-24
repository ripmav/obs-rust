//! Port of `wasapi-output.c` (S-065 §4.2–§4.5): the monitor
//! ([`WasapiMonitor`], C `struct audio_monitor`), its lifecycle
//! (create/reset/destroy), the init sequence (R07/R08), the playback path
//! (R10 — resample → A/V delay loop → volume → render write) and the
//! reconnect teardown (R11).
//!
//! Reference quirks handled here (S-065 §4 / §6):
//!
//! - **Q-2** (double Stop): [`free_for_reconnect`] keeps the C's
//!   `client->Stop()` twice (once per COM pointer block) — the spec allows
//!   either ("keep the double-stop order or drop the second stop with no
//!   observable change"); the port keeps it.
//! - **Q-3** (dead fields): the C's `lowest_audio_offset` / `delay_size`
//!   are deleted (the spec's "Required: the port MAY delete them").
//! - **Q-7** (GetBuffer failure = full reconnect): kept — the reconnect
//!   path is the backend's only error recovery.
//! - **Q-9** (the copied SRWLOCK): the C's `create` `bmemdup`s an
//!   initialized lock; the port's `Mutex` is re-initialized per struct —
//!   no lock object is ever copied (observable behaviour unchanged).
//! - **Q-10** (the extensible cast): the channel mask is read only for
//!   `WAVE_FORMAT_EXTENSIBLE` formats (the documented deviation —
//!   [`crate::device::mix_format_speakers`]).
//! - **§2 / S-055 Q-3** (unconditional callback removal): the free routine
//!   removes the capture callback even for a monitor that never added it
//!   (a failed create) — not guarded on "did we add one".
//!
//! The C's `DEBUG_AUDIO`-gated `blog` calls are dead code (the ifdef is
//! commented out) — not ported.

use std::os::raw::c_void;
use std::ptr::NonNull;
use std::sync::Mutex;

use obs_media_io::enums::{AudioFormat, ResampleInfo};

use crate::delay::DelayState;
use crate::device;
use crate::engine;
use crate::enumerate;
use crate::ffi;
use crate::log::{self, InitError};
use crate::source::{AudioInput, SourceState};

/// C `math-defs.h`: `EPSILON` 1e-4f; `close_float(f1, f2, eps)` is
/// `fabsf(f1 - f2) <= eps` — the volume scaling skips when the user volume
/// is within EPSILON of 1.0 (S-065-R10 step 7 / S-009).
const EPSILON: f32 = 1e-4;

/// C `audio_monitor_init_wasapi`'s `Initialize` buffer duration: 10 000 000
/// (1 s in 100 ns units — R08 step 5).
const BUFFER_DURATION_100NS: i64 = 10_000_000;

/// C `struct audio_monitor` (wasapi-output.c). Q-3: the dead fields
/// (`lowest_audio_offset`, `delay_size`) are deleted. The fields the
/// playback path guards live in [`Playback`]; the rest (source/ignore/
/// source_has_video) are set at init and read at the lifecycle/playback
/// boundaries, as in C.
pub struct WasapiMonitor {
    /// The registry id (C uses the heap pointer as the identity).
    id: usize,
    /// C `source` — the owning source (`None` only for the pre-init local
    /// struct; C's zero-init is NULL and the free routine checks it).
    source: Option<NonNull<SourceState>>,
    /// C `ignore` — the feedback-loop "ignore" mode (R07 step 2b): no
    /// stream, no callbacks.
    ignore: bool,
    /// C `source_has_video` — set at `init_final` (R16): the delay loop
    /// runs only for video sources.
    source_has_video: bool,
    /// C `playback_mutex` — the per-monitor lock (R10/R14: playback +
    /// reset hold it exclusively; playback try-locks — busy → skip).
    /// Q-9: the C's `bmemdup` copies an initialized SRWLOCK; the port's
    /// `Mutex` is re-initialized per struct — no lock object is ever copied.
    playback: Mutex<Playback>,
}

/// The playback state C guards with `playback_mutex` — the fields
/// `on_audio_playback` / `free_for_reconnect` / `audio_monitor_free` touch
/// under it. The Rust port keeps them behind the monitor's `Mutex` — the
/// same critical section, with the guard owning the borrow instead of an
/// SRWLOCK.
struct Playback {
    /// C `client` — the IAudioClient (`None` after [`free_for_reconnect`]
    /// until the next playback re-inits — R10 step 2's lazy reconnect).
    client: Option<*mut c_void>,
    /// C `render` — the IAudioRenderClient.
    render: Option<*mut c_void>,
    /// C `resampler` — the engine seam (created from the engine factory,
    /// R08 step 6; the numerics are S-044/P2-06.2's, not this crate's).
    resampler: Option<Box<dyn obs_media_io::resampler::Resampler>>,
    /// C's delay-loop bookkeeping (R10a): `last_recv_time` /
    /// `prev_video_ts` / `time_since_prev` / `delay_buffer` / `buf` +
    /// `sample_rate` / `channels` (set from the mix format at init —
    /// R08 step 6).
    delay: DelayState,
}

impl WasapiMonitor {
    /// The C `{0}`-initialised local monitor struct (create/reset build one
    /// before init). Q-9: the port's `Mutex` is fresh per struct — the C's
    /// copied-lock problem does not exist here.
    fn empty() -> Self {
        Self {
            id: 0,
            source: None,
            ignore: false,
            source_has_video: false,
            playback: Mutex::new(Playback {
                client: None,
                render: None,
                resampler: None,
                delay: DelayState::new(0, 0),
            }),
        }
    }
}

/// The source-driven lifecycle (the C `audio_monitor_*` trio) — the inherent
/// impl of [`WasapiBackend`] (defined in `lib.rs`); the `MonitorBackend` impl
/// there is the contract surface.
impl crate::WasapiBackend {
    /// C `audio_monitor_create` (S-065-R13): init in a local struct; on
    /// failure run the free routine and return `None` — nothing registered.
    /// On success register with the engine mirror (the list push **before**
    /// `init_final` — R16: a callback firing before the push would find the
    /// monitor already in the list), then `init_final`.
    ///
    /// The monitor is **heap-allocated** (C: `bmemdup(&monitor, ...)`): the
    /// source holds a back-pointer to it (the capture-callback param), and
    /// a stack value would move to the caller — staling that pointer. The
    /// Box's heap address is stable across the move, so the back-pointer
    /// stays valid (the C ownership model: the monitor outlives its
    /// registration).
    pub fn create(source: &mut SourceState) -> Option<Box<WasapiMonitor>> {
        let mut monitor = Box::new(WasapiMonitor::empty());
        if !monitor_init(&mut monitor, source) {
            monitor_free(&mut monitor);
            return None;
        }
        monitor.id = engine::register_monitor();
        monitor_init_final(&mut monitor, source);
        Some(monitor)
    }

    /// C `audio_monitor_reset` (S-065-R14): hold the old monitor's playback
    /// lock across the fresh init; on success free the old, overwrite,
    /// re-add the capture callback; on failure free the fresh — the old
    /// monitor is untouched (R14: "safe on failure" — unlike PulseAudio
    /// D-3, the WASAPI reset leaves no dangling state).
    pub fn reset(monitor: &mut WasapiMonitor, source: &mut SourceState) {
        let mut fresh = WasapiMonitor::empty();
        // C: AcquireSRWLockExclusive(&monitor->playback_mutex) across the
        // init of the fresh struct (the playback callback on the old
        // monitor try-locks → skipped while the re-init runs).
        let ok = {
            let _guard = monitor.playback.lock().expect("playback mutex poisoned");
            monitor_init(&mut fresh, source)
        };
        if ok {
            monitor_free(monitor);
            // C's identity is the heap pointer (`*monitor = new_monitor`
            // keeps the same address, so the registry entry survives); the
            // port's registry key is `id` — preserve it across the re-init
            // (the fresh struct's id is 0).
            let id = monitor.id;
            *monitor = fresh;
            monitor.id = id;
            monitor_init_final(monitor, source);
        } else {
            monitor_free(&mut fresh);
        }
    }

    /// C `audio_monitor_destroy` (S-065-R15): `None` is a no-op; otherwise
    /// the free routine + erase from the engine registry. (C frees the heap
    /// struct; the Rust caller owns the value — the trait's `destroy` takes
    /// `Option<&mut Monitor>`.)
    pub fn destroy(monitor: Option<&mut WasapiMonitor>) {
        let Some(monitor) = monitor else {
            return;
        };
        monitor_free(monitor);
        engine::unregister_monitor(monitor.id);
    }
}

/// C `audio_monitor_init` (S-065-R07): the init steps in order; each
/// failure is `false`. The caller runs the free routine on failure.
fn monitor_init(monitor: &mut WasapiMonitor, source: &SourceState) -> bool {
    // C step 1: `monitor->source = source` — the first line, before any
    // failure path (the free routine's Q-3 removal + every log prefix need
    // it).
    monitor.source = Some(NonNull::from(source));

    // C step 2: no monitoring device → warn + fail. Q-4: only NULL fails —
    // an empty id proceeds (R08's GetDevice fails on it, logged there).
    // (WASAPI logs here; PulseAudio does not — S-055 R37/D-2.)
    let Some(id) = engine::monitoring_device_id() else {
        log::warn(&source_name(monitor), &InitError::NoDeviceId.text());
        return false;
    };

    // C step 2b (R07a): the feedback-loop check — a do-not-self-monitor
    // source whose own device setting matches the monitoring device is
    // created in ignore mode (no stream, no callbacks). **No log** (Q-1 —
    // unlike PulseAudio's "Prevented feedback-loop", S-055 R37).
    if source.do_not_self_monitor() {
        let s_dev_id = source.settings_device_id();
        if enumerate::devices_match(s_dev_id, Some(&id)) {
            monitor.ignore = true;
            return true;
        }
    }

    // C steps 3/4: InitializeSRWLock + the WASAPI init. Q-9: the port's
    // Mutex needs no initialization step (and no lock object is ever
    // copied — create/reset build fresh structs).
    init_wasapi(monitor)
}

/// C `audio_monitor_init_final` (S-065-R16): ignore → nothing; else record
/// `source_has_video` and add the playback callback.
fn monitor_init_final(monitor: &mut WasapiMonitor, source: &mut SourceState) {
    if monitor.ignore {
        return;
    }
    monitor.source_has_video = source.has_video();
    source.add_audio_capture_callback(monitor);
}

/// C `audio_monitor_free` (S-065-R12): the free routine used by the
/// create-failure, reset and destroy paths. In ignore mode it returns
/// immediately. The C runs it without the playback lock (the struct is
/// freed/overwritten afterwards); the port takes the lock for the teardown
/// — the same critical section the playback path guards (strictly safer
/// than the C's unlocked free; observably identical under the engine's
/// monitor-lifetime serialization, S-040).
fn monitor_free(monitor: &mut WasapiMonitor) {
    if monitor.ignore {
        return;
    }
    // C: `if (monitor->source) obs_source_remove_audio_capture_callback(...)`
    // — unconditional (Q-3 shape: even for a monitor that never added one).
    if let Some(mut source) = monitor.source {
        // SAFETY: the source outlives the monitor (the `source` module's
        // lifetime invariant); no other reference to it is live during this
        // synchronous call.
        unsafe { source.as_mut() }.remove_audio_capture_callback();
    }
    let mut pb = monitor.playback.lock().expect("playback mutex poisoned");
    // C: `if (monitor->client) Stop()`, then safe_release(client),
    // safe_release(render) — the single-stop order (the double-stop is
    // [`free_for_reconnect`]'s, Q-2).
    if let Some(client) = pb.client {
        // SAFETY: `client` is a live IAudioClient (the caller's invariant —
        // set only by a successful Activate).
        let _ = unsafe { ffi::stop(client) };
    }
    if let Some(client) = pb.client.take() {
        // SAFETY: `client` is live (one reference).
        unsafe { ffi::release(client) };
    }
    if let Some(render) = pb.render.take() {
        // SAFETY: `render` is live (one reference).
        unsafe { ffi::release(render) };
    }
    pb.resampler = None;
    pb.delay.free_buffers();
}

/// C `audio_monitor_free_for_reconnect` (S-065-R11): the playback-failure
/// teardown — the next playback call re-runs [`init_wasapi`] lazily (R10
/// step 2). Q-2: the C calls `client->Stop()` twice (once per COM pointer
/// block); kept (the spec allows either — "keep the double-stop order or
/// drop the second stop with no observable change"; the port keeps it).
fn free_for_reconnect(pb: &mut Playback) {
    if let Some(client) = pb.client {
        // SAFETY: `client` is a live IAudioClient.
        let _ = unsafe { ffi::stop(client) };
    }
    if let Some(render) = pb.render.take() {
        // SAFETY: `render` is live (one reference).
        unsafe { ffi::release(render) };
    }
    if let Some(client) = pb.client.take() {
        // SAFETY: `client` is live (one reference).
        let _ = unsafe { ffi::stop(client) };
        // SAFETY: `client` is live (one reference).
        unsafe { ffi::release(client) };
    }
    pb.resampler = None;
    pb.delay.free_buffers();
}

/// C `audio_monitor_init_wasapi` (S-065-R08): the device → client → format
/// → resampler → render-client → start sequence. Every failure logs the
/// §4.6 warn line and returns `false` after releasing the enumerator +
/// freeing the mix format (the C's `fail:` label — the port's
/// [`InitScratch`] Drop guard, which runs on every exit, success included:
/// the C's success path falls through to the same cleanup). The
/// client/render/resampler stay in the playback state on failure — the
/// monitor's free routines own them, as in C (the `fail:` label does not
/// release them either).
///
/// The caller holds (or has freshly created) the monitor's playback lock —
/// this function takes the playback state by reference, never locks itself
/// (the lazy-reconnect path runs under the lock; the create path's lock is
/// uncontended).
fn init_wasapi(monitor: &mut WasapiMonitor) -> bool {
    // The log prefix needs the source name (the C's `do_log` reads
    // `obs_source_get_name(monitor->source)`).
    let name = source_name(monitor);
    let pb: &mut Playback = monitor.playback.get_mut().expect("playback mutex poisoned");
    init_wasapi_inner(&name, pb)
}

fn init_wasapi_inner(name: &str, pb: &mut Playback) -> bool {
    // R08 step 1: CoCreateInstance the enumerator.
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
        log::warn(name, &InitError::CreateEnumerator(hr).text());
        return false;
    }

    // The C's `fail:` label (release the enumerator + free the mix format)
    // runs on every exit — success included (the C falls through to it);
    // the Drop guard mirrors that.
    let mut scratch = InitScratch {
        enumerator: Some(enumerator),
        wfex: None,
    };

    // R08 step 2: the device — "default" → the default render endpoint;
    // otherwise the id as UTF-16. The id is re-read from the engine mirror
    // (the C re-reads `obs->audio.monitoring_device_id`); a NULL id here is
    // unreachable (R07 step 2 gates it) — treated as "" (Q-4's empty-id
    // path: GetDevice fails, logged below). The C's `strcmp(id, ...)` on a
    // NULL id would crash; the port's "" path is the safe superset.
    let id = engine::monitoring_device_id().unwrap_or_default();
    let device = if id == "default" {
        // SAFETY: `scratch.enumerator` is a live IMMDeviceEnumerator (just
        // created); the out-param is valid storage.
        unsafe { ffi::get_default_audio_endpoint(enumerator, ffi::E_RENDER, ffi::E_CONSOLE) }
    } else {
        let w_id = utf16_from_utf8(&id);
        // SAFETY: `w_id` is valid NUL-terminated UTF-16 storage, live for
        // the call; `enumerator` is live.
        unsafe { ffi::get_device(enumerator, w_id.as_ptr()) }
    };
    let device = match device {
        Ok(device) => device,
        Err(hr) => {
            log::warn(name, &InitError::GetDevice(hr).text());
            return false;
        }
    };

    // R08 step 3: Activate → the client. The device is released
    // immediately — **before the error check** (the C's order).
    // SAFETY: `device` is a live IMMDevice (the call just succeeded); the
    // out-param is valid storage; `activation_params` is NULL (the C's).
    let activate = unsafe {
        ffi::activate(
            device,
            &ffi::IID_IAUDIOCLIENT,
            ffi::CLSCTX_ALL,
            std::ptr::null(),
        )
    };
    // SAFETY: `device` holds one reference; Release drops it (the C's
    // immediate release — before the error check).
    unsafe { ffi::release(device) };
    let client = match activate {
        Ok(client) => client,
        Err(hr) => {
            log::warn(name, &InitError::ActivateDevice(hr).text());
            return false;
        }
    };
    // SAFETY: Activate succeeded — the returned pointer is a live
    // IAudioClient (one reference, owned by the playback state).
    pb.client = Some(client);

    // R08 step 4: the mix format.
    // SAFETY: `client` is a live IAudioClient; on success the format is
    // CoTaskMem-allocated.
    let wfex = match unsafe { ffi::get_mix_format(client) } {
        Ok(wfex) => wfex,
        Err(hr) => {
            log::warn(name, &InitError::GetMixFormat(hr).text());
            return false;
        }
    };
    // The format is owned from here — the guard frees it on every exit.
    scratch.wfex = Some(wfex.cast());

    // R08 step 5: Initialize (shared mode, 1 s buffer, no periodicity).
    // SAFETY: `client` is live; `wfex` is the CoTaskMem format from step 4
    // (live — the guard owns it); the session GUID is NULL (the C's).
    if let Err(hr) = unsafe {
        ffi::initialize(
            client,
            ffi::AUDCLNT_SHAREMODE_SHARED,
            0,
            BUFFER_DURATION_100NS,
            0,
            wfex,
            std::ptr::null(),
        )
    } {
        log::warn(name, &InitError::Initialize(hr).text());
        return false;
    }

    // R08 step 6: the resampler — engine FLOAT_PLANAR → the device's mix
    // format (packed float). Q-10: the C casts the mix format to
    // WAVEFORMATEXTENSIBLE to read `dwChannelMask`; the port reads the mask
    // only for extensible formats (the documented deviation —
    // [`crate::device::mix_format_speakers`]).
    let (output_rate, output_speakers) = engine::output_info();
    // SAFETY: `wfex` points to a live WAVEFORMATEX (the C's
    // CoTaskMem allocation — at least 18 bytes); the three fields are at
    // the same offsets in every layout.
    let (w_format_tag, n_channels, n_samples_per_sec) = unsafe {
        (
            (*wfex).w_format_tag,
            (*wfex).n_channels,
            (*wfex).n_samples_per_sec,
        )
    };
    let channel_mask = if w_format_tag == device::WAVE_FORMAT_EXTENSIBLE {
        // SAFETY: the extensible cast + the mask read are confined to the
        // Q-10 guard — for WAVE_FORMAT_EXTENSIBLE the allocation is at
        // least sizeof(WAVEFORMATEXTENSIBLE) (GetMixFormat's own size for
        // that tag).
        unsafe { (*wfex.cast::<ffi::WaveFormatExtensible>()).channel_mask }
    } else {
        0
    };
    let to_speakers = device::mix_format_speakers(w_format_tag, channel_mask, n_channels);
    pb.delay.sample_rate = n_samples_per_sec;
    pb.delay.channels = u32::from(n_channels);
    let from = ResampleInfo {
        samples_per_sec: output_rate,
        format: AudioFormat::FloatPlanar,
        speakers: output_speakers,
    };
    let to = ResampleInfo {
        samples_per_sec: n_samples_per_sec,
        format: AudioFormat::Float,
        speakers: to_speakers,
    };
    match engine::create_resampler(&to, &from) {
        Some(resampler) => pb.resampler = Some(resampler),
        // C: **no log** on resampler failure (R08 step 6) — the resampler
        // is NULL; free/free_for_reconnect handle it (R09/R12).
        None => return false,
    }

    // R08 step 7: GetBufferSize — the value is unused (the C keeps the
    // call: it validates the device state — S-065 §9 open question 1).
    let mut buffer_frames: u32 = 0;
    // SAFETY: `client` is live; the out-param is valid storage.
    if let Err(hr) = unsafe { ffi::get_buffer_size(client, &mut buffer_frames) } {
        log::warn(name, &InitError::GetBufferSize(hr).text());
        return false;
    }

    // R08 step 8: the render client.
    // SAFETY: `client` is live; the out-param is valid storage; on success
    // it holds a new COM reference.
    let render = match unsafe { ffi::get_service(client, &ffi::IID_IAUDIORENDERCLIENT) } {
        Ok(render) => render,
        Err(hr) => {
            log::warn(name, &InitError::GetRenderClient(hr).text());
            return false;
        }
    };
    pb.render = Some(render);

    // R08 step 9: start.
    // SAFETY: `client` is live.
    if let Err(hr) = unsafe { ffi::start(client) } {
        log::warn(name, &InitError::Start(hr).text());
        return false;
    }

    true
    // (the scratch guard releases the enumerator + frees the mix format —
    // the C's `fail:` tail, which the success path also runs.)
}

/// The C `fail:` label's cleanup (release the enumerator + free the mix
/// format) — runs on every exit of the init, success included (the C falls
/// through to `fail:`).
struct InitScratch {
    enumerator: Option<*mut c_void>,
    wfex: Option<*mut c_void>,
}

impl Drop for InitScratch {
    fn drop(&mut self) {
        if let Some(enumerator) = self.enumerator.take() {
            // SAFETY: the enumerator is a live IMMDeviceEnumerator owned by
            // this guard (one reference).
            unsafe { ffi::release(enumerator) };
        }
        if let Some(wfex) = self.wfex.take() {
            // SAFETY: `wfex` was CoTaskMem-allocated by GetMixFormat (one
            // allocation, owned by this guard).
            unsafe { ffi::CoTaskMemFree(wfex) };
        }
    }
}

/// C `on_audio_playback` (S-065-R10): the source's capture callback —
/// resample, A/V delay, volume, render write. `muted` is ignored (the
/// monitor plays regardless of source mute — S-065 §2).
pub(crate) fn on_audio_playback(
    monitor: &mut WasapiMonitor,
    source: &SourceState,
    audio: &AudioInput<'_>,
    muted: bool,
) {
    let _ = muted; // C: UNUSED_PARAMETER(muted)
    // The log prefix needs the source name (the C's `do_log`).
    let name = source_name(monitor);
    // C: TryAcquireSRWLockExclusive — busy → return (the only early exit).
    let Ok(mut pb) = monitor.playback.try_lock() else {
        return;
    };
    // C: skip data while the source has no active references.
    if source.activate_refs() == 0 {
        return;
    }
    // C: lazy reconnect (R10 step 2) — a failed re-init runs the reconnect
    // teardown (R11); the next playback call tries again.
    if pb.client.is_none() && !init_wasapi_inner(&name, &mut pb) {
        free_for_reconnect(&mut pb);
        return;
    }
    // The resampler — present after any successful init (a failed one
    // leaves no client → the lazy-reconnect path above; the defensive
    // return covers the transient client-set/resampler-null window, which
    // playback never observes — C would deref a NULL resampler there).
    // (The guard's `DerefMut` borrows the whole playback state, so every
    // other field the path needs — `channels`, `client`, `render` — is
    // read out BEFORE the outstanding borrows below; the reads are copies,
    // the C reads the struct fields directly.)
    let channels = pb.delay.channels as usize;
    let Some(resampler) = pb.resampler.as_mut() else {
        return;
    };
    // C: resample (planar → packed float); failure → skip, no log.
    let outcome = match resampler.resample(audio.planes, audio.frames) {
        Ok(outcome) => outcome,
        Err(_) => return,
    };
    let frames = outcome.frames;
    let ts_offset = outcome.ts_offset;
    // C: `resample_data[0]` — the packed float plane. The C's stack buffer
    // is caller-owned; the Rust resampler hands out borrowed planes — the
    // copy is what lets the delay loop / volume path own the data (the
    // delay loop may replace the C's `*data` with the scratch buffer).
    let sample_count = frames as usize * channels;
    let mut resample = vec![0f32; sample_count];
    // The plane bytes → f32 (native-endian — the resampler's output is the
    // platform float representation, as in C). A short plane fills the
    // remainder with zeros (the C over-reads — UB; unreachable: the
    // resampler's output plane is `frames * channels` samples).
    for (dst, chunk) in resample
        .iter_mut()
        .zip(outcome.planes[0].as_chunks::<4>().0)
    {
        *dst = f32::from_ne_bytes(*chunk);
    }

    // C: GetCurrentPadding — failure → the full reconnect (R10 step 4).
    let Some(client) = pb.client else {
        return; // defensive — the lazy-reconnect path above guarantees one
    };
    // SAFETY: `client` is a live IAudioClient; the out-param is valid
    // storage.
    let pad = match unsafe { ffi::get_current_padding(client) } {
        Ok(pad) => pad,
        Err(_) => {
            free_for_reconnect(&mut pb);
            return;
        }
    };
    // The render client — the C reads `monitor->render` after the delay
    // loop; the copy is hoisted here (nothing between the two points can
    // change it — only init/free_for_reconnect do, and neither runs in
    // between), so the outstanding `final_data` borrow below does not
    // overlap the field read.
    let Some(render) = pb.render else {
        return; // defensive — init sets the render client whenever the client is set
    };

    // C: the decouple check + the delay loop (video sources, coupled only;
    // non-video and decoupled sources skip it — the raw resample output
    // goes straight to the device).
    let decouple = source.async_unbuffered() && source.async_decoupled();
    let mut played_frames = frames;
    let final_data: &mut [f32] = if monitor.source_has_video && !decouple {
        // C: ts = audio_data->timestamp - ts_offset (u64 wrap — the C's
        // arithmetic).
        let ts = audio.timestamp.wrapping_sub(ts_offset);
        match pb.delay.process_audio_delay(
            now_ns(),
            source.last_frame_ts(),
            source.sync_offset(),
            ts,
            frames,
            &resample,
            pad,
        ) {
            // C: process_audio_delay false → goto unlock (the block stays
            // in / is cut from the delay buffer — R10a).
            None => return,
            Some(play) => {
                played_frames = play.frames;
                play.data
            }
        }
    } else {
        &mut resample[..]
    };

    // C: GetBuffer (Q-7: a failure — e.g. the shared buffer is full — is a
    // full reconnect; the reconnect path is the backend's only error
    // recovery).
    // SAFETY: `render` is a live IAudioRenderClient; on success it points
    // into the client's buffer (valid until ReleaseBuffer).
    let output = match unsafe { ffi::get_buffer(render, played_frames) } {
        Ok(output) => output,
        Err(_) => {
            free_for_reconnect(&mut pb);
            return;
        }
    };

    // C: the volume — scale unless within EPSILON of 1.0 (no clipping —
    // S-065-R10 step 7 / S-009 close_float). The C scales
    // `resample_data[0]` (the final pointer — the scratch or the resample
    // output) in place; the port scales the slice it is about to copy.
    let vol = source.user_volume();
    if !close_float(vol, 1.0, EPSILON) {
        for sample in final_data.iter_mut() {
            *sample *= vol;
        }
    }

    // C: memcpy(output, resample_data[0], resample_frames * channels *
    // sizeof(float)).
    // SAFETY: `output` points to the render client's buffer, which holds
    // at least `played_frames` frames × `channels` floats (GetBuffer's
    // contract); `final_data` holds exactly that many samples (the delay
    // loop's scratch is sized to the popped block; the raw path to the
    // resample output).
    let bytes =
        unsafe { std::slice::from_raw_parts_mut(output, played_frames as usize * channels * 4) };
    for (dst, sample) in bytes
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(final_data.iter().copied())
    {
        dst.copy_from_slice(&sample.to_ne_bytes());
    }

    // C: ReleaseBuffer — failure → the full reconnect.
    // SAFETY: `render` is live; the buffer from the matching GetBuffer is
    // live.
    if unsafe { ffi::release_buffer(render, played_frames, 0) }.is_err() {
        free_for_reconnect(&mut pb);
    }
}

/// C `close_float` (S-009): `fabsf(f1 - f2) <= eps` — the volume-scaling
/// gate (within EPSILON of 1.0 → no scaling, S-065-R10 step 7).
fn close_float(f1: f32, f2: f32, eps: f32) -> bool {
    (f1 - f2).abs() <= eps
}

/// C `os_gettime_ns()` (S-023 R100) — the monotonic clock, in ns. The
/// port: a process-lifetime [`std::time::Instant`] baseline — monotonic,
/// and on Windows std's Instant is QPC-backed (the same source the C's
/// Windows `os_gettime_ns` uses). Only differences are consumed (the R10a
/// staleness cut), so the epoch is unobservable.
fn now_ns() -> u64 {
    static BASE: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    u64::try_from(
        BASE.get_or_init(std::time::Instant::now)
            .elapsed()
            .as_nanos(),
    )
    .unwrap_or(u64::MAX)
}

/// The C `do_log` prefix's source name (`obs_source_get_name`). The source
/// is always set before any log (R07 step 1 precedes every warn); the
/// fallback mirrors glibc's `printf("%s", NULL)`.
fn source_name(monitor: &WasapiMonitor) -> String {
    match monitor.source {
        Some(source) => {
            // SAFETY: the source outlives the monitor (the `source` module's
            // lifetime invariant).
            unsafe { source.as_ref() }.name().to_owned()
        }
        None => "(null)".to_owned(),
    }
}

/// C `os_utf8_to_wcs(id, 0, w_id, 512)` (S-023) — the device id as
/// NUL-terminated UTF-16 (the C's 512-wchar buffer: 511 units + the NUL).
/// The engine side supplies a valid UTF-8 `String` (the C's invalid-input
/// → empty-string path is unreachable); an oversized id truncates at 511
/// units (the C's R18/D-1 failure path yields the empty string → GetDevice
/// fails either way — device ids never approach 512 units).
fn utf16_from_utf8(id: &str) -> Vec<u16> {
    id.encode_utf16()
        .take(511)
        .chain(std::iter::once(0))
        .collect()
}
