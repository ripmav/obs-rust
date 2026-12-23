//! The source-side inputs the WASAPI backend reads (C: `obs_source_t` + the
//! `obs_source_*` accessors, S-065 §4.2/§4.4).
//!
//! The real source type lands with the engine port (P4-05) — the
//! `MonitorBackend` docs defer it here — so until then this crate carries
//! the source side as plain state: the P2-15.2 fake-source pattern (the
//! pulse backend's `SourceState`). [`SourceState`] owns the per-source
//! fields the backend reads (name, user volume, activate refs, the
//! do-not-self-monitor flag, the `device_id` setting, the video flag, the
//! sync offset, the last video frame ts, the async flags) plus the
//! capture-callback registration the monitor performs (C
//! `obs_source_add/remove_audio_capture_callback`).
//!
//! # Lifetime invariant (as in C)
//!
//! A registered monitor's capture callback points back at the
//! [`SourceState`] (and vice versa — C's `monitor->source` / the callback's
//! `param`). Both must outlive the registration: destroy the monitor (or
//! reset it) before dropping the source. The engine port owns the real
//! object lifetimes.

use std::ptr::NonNull;

use crate::output::WasapiMonitor;

/// The audio delivery the monitor's capture callback receives (C `struct
/// audio_data`, audio-io.h — the monitor reads `frames` + the plane
/// pointers + `timestamp`).
///
/// The planes are the FLOAT_PLANAR plane **bytes** at the engine output rate
/// (the monitor's resampler is created with `from.format =
/// AUDIO_FORMAT_FLOAT_PLANAR`, S-065-R08 step 6 — C passes `audio_data->data`
/// as `const uint8_t *const input[]` and the resampler reinterprets per its
/// src geometry). `timestamp` is the delay loop's audio clock (C
/// `audio_data->timestamp`, S-065-R10 step 5).
pub struct AudioInput<'a> {
    /// C `audio_data->frames`.
    pub frames: u32,
    /// C `audio_data->data[]` — one slice per plane (FLOAT_PLANAR bytes).
    pub planes: &'a [&'a [u8]],
    /// C `audio_data->timestamp` (ns).
    pub timestamp: u64,
}

/// The source-side state the WASAPI backend reads (see the module docs).
pub struct SourceState {
    /// C `obs_source_get_name` (every log line's prefix — R08).
    name: String,
    /// C `source->user_volume` (read per playback packet, S-065-R10 step 7).
    user_volume: f32,
    /// C `source->activate_refs` (data is skipped while 0, S-065-R10 step 1).
    activate_refs: u32,
    /// C `source->info.output_flags & OBS_SOURCE_DO_NOT_SELF_MONITOR` (512).
    do_not_self_monitor: bool,
    /// C the source's `device_id` setting (read for the feedback-loop check,
    /// S-065-R07 step 2b; `None` = no setting → no match).
    settings_device_id: Option<String>,
    /// C `source->info.output_flags & OBS_SOURCE_VIDEO` (read at
    /// `init_final` — R16: the delay loop runs only for video sources).
    has_video: bool,
    /// C `source->sync_offset` (ns — the delay loop adds it to the block
    /// ts, S-065-R10a).
    sync_offset: i64,
    /// C `source->last_frame_ts` (the source's last video frame timestamp —
    /// the delay loop's video clock, S-065-R10a).
    last_frame_ts: u64,
    /// C `source->async_unbuffered` (the decouple check, S-065-R10 step 5).
    async_unbuffered: bool,
    /// C `source->async_decoupled` (the decouple check, S-065-R10 step 5).
    async_decoupled: bool,
    /// The registered capture callback's param (C's callback `param` — the
    /// monitor).
    cap_monitor: Option<NonNull<WasapiMonitor>>,
    /// C `obs_source_add_audio_capture_callback` calls.
    cap_adds: u32,
    /// C `obs_source_remove_audio_capture_callback` calls — unconditional
    /// (the Q-3 shape: the free routine removes even for a monitor that
    /// never added one).
    cap_removes: u32,
}

impl SourceState {
    /// A fresh source (the engine-typical defaults: volume 1.0,
    /// activate_refs 1).
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            user_volume: 1.0,
            activate_refs: 1,
            do_not_self_monitor: false,
            settings_device_id: None,
            has_video: false,
            sync_offset: 0,
            last_frame_ts: 0,
            async_unbuffered: false,
            async_decoupled: false,
            cap_monitor: None,
            cap_adds: 0,
            cap_removes: 0,
        }
    }

    /// Set the user volume (C `source->user_volume`).
    pub fn set_user_volume(&mut self, volume: f32) {
        self.user_volume = volume;
    }

    /// Set the activate-ref count (C `source->activate_refs`).
    pub fn set_activate_refs(&mut self, refs: u32) {
        self.activate_refs = refs;
    }

    /// Set the do-not-self-monitor flag (C `OBS_SOURCE_DO_NOT_SELF_MONITOR`).
    pub fn set_do_not_self_monitor(&mut self, do_not_self_monitor: bool) {
        self.do_not_self_monitor = do_not_self_monitor;
    }

    /// Set the `device_id` setting (C the source's settings; `None` = absent).
    pub fn set_settings_device_id(&mut self, device_id: Option<&str>) {
        self.settings_device_id = device_id.map(str::to_owned);
    }

    /// Set the video flag (C `source->info.output_flags & OBS_SOURCE_VIDEO`
    /// — read at `init_final`, R16).
    pub fn set_has_video(&mut self, has_video: bool) {
        self.has_video = has_video;
    }

    /// Set the sync offset (C `source->sync_offset`, ns — the delay loop,
    /// R10a).
    pub fn set_sync_offset(&mut self, sync_offset: i64) {
        self.sync_offset = sync_offset;
    }

    /// Set the last video frame timestamp (C `source->last_frame_ts` — the
    /// delay loop's video clock, R10a).
    pub fn set_last_frame_ts(&mut self, last_frame_ts: u64) {
        self.last_frame_ts = last_frame_ts;
    }

    /// Set the async flags (C `source->async_unbuffered` /
    /// `source->async_decoupled` — the decouple check, R10 step 5).
    pub fn set_async(&mut self, unbuffered: bool, decoupled: bool) {
        self.async_unbuffered = unbuffered;
        self.async_decoupled = decoupled;
    }

    /// Whether the source has a registered capture callback.
    pub fn has_capture_callback(&self) -> bool {
        self.cap_monitor.is_some()
    }

    /// Capture-callback adds so far.
    pub fn capture_adds(&self) -> u32 {
        self.cap_adds
    }

    /// Capture-callback removes so far.
    pub fn capture_removes(&self) -> u32 {
        self.cap_removes
    }

    /// Fire the registered capture callback (the engine fires a source's
    /// capture callbacks when it renders audio; `muted` is passed through
    /// but ignored by the monitor — S-065 §2).
    pub fn feed(&self, audio: &AudioInput<'_>) {
        if let Some(mut monitor) = self.cap_monitor {
            // SAFETY: `cap_monitor` was registered by the monitor's
            // init_final while `self` was alive (the module-docs lifetime
            // invariant); the callback runs synchronously and does not
            // touch the registration itself.
            unsafe { crate::output::on_audio_playback(monitor.as_mut(), self, audio, false) };
        }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn user_volume(&self) -> f32 {
        self.user_volume
    }

    pub(crate) fn activate_refs(&self) -> u32 {
        self.activate_refs
    }

    pub(crate) fn do_not_self_monitor(&self) -> bool {
        self.do_not_self_monitor
    }

    pub(crate) fn settings_device_id(&self) -> Option<&str> {
        self.settings_device_id.as_deref()
    }

    pub(crate) fn has_video(&self) -> bool {
        self.has_video
    }

    pub(crate) fn sync_offset(&self) -> i64 {
        self.sync_offset
    }

    pub(crate) fn last_frame_ts(&self) -> u64 {
        self.last_frame_ts
    }

    pub(crate) fn async_unbuffered(&self) -> bool {
        self.async_unbuffered
    }

    pub(crate) fn async_decoupled(&self) -> bool {
        self.async_decoupled
    }

    /// C `obs_source_add_audio_capture_callback(source, on_audio_playback,
    /// monitor)`.
    pub(crate) fn add_audio_capture_callback(&mut self, monitor: &mut WasapiMonitor) {
        self.cap_monitor = Some(NonNull::from(monitor));
        self.cap_adds += 1;
    }

    /// C `obs_source_remove_audio_capture_callback` — **unconditional** (the
    /// Q-3 shape: the free routine removes even for a monitor that never
    /// added one; the engine port counts the call either way).
    pub(crate) fn remove_audio_capture_callback(&mut self) {
        self.cap_monitor = None;
        self.cap_removes += 1;
    }
}

impl obs_audio_monitor::Source for SourceState {}
