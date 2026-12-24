//! The source-side inputs the CoreAudio backend reads (C: `obs_source_t` +
//! the `obs_source_*` accessors, S-065 §5.2/§5.3).
//!
//! The real source type lands with the engine port (P4-05) — the
//! `MonitorBackend` docs defer it here — so until then this crate carries
//! the source side as plain state: the P2-15.2/.3 fake-source pattern (the
//! wasapi backend's `SourceState`). [`SourceState`] owns the per-source
//! fields the backend reads (user volume, activate refs, the
//! do-not-self-monitor flag, the `device_id` setting) plus the
//! capture-callback **and pause-callback** registrations the monitor
//! performs (C `obs_source_add/remove_audio_capture_callback` **and**
//! `obs_source_add/remove_audio_pause_callback` — the osx backend adds
//! both, S-065-R24a/R29).
//!
//! # Lifetime invariant (as in C)
//!
//! A registered monitor's callbacks point back at the [`SourceState`] (and
//! vice versa — C's `monitor->source` / the callback's `param`). Both must
//! outlive the registration: destroy the monitor (or reset it) before
//! dropping the source. The engine port owns the real object lifetimes.

use std::ptr::NonNull;

use crate::output::CoreAudioMonitor;

/// The audio delivery the monitor's capture callback receives (C `struct
/// audio_data`, audio-io.h — the monitor reads `frames` + the plane
/// pointers; the CoreAudio backend ignores the timestamp — no delay loop,
/// S-065 §9 open question 3).
///
/// The planes are the FLOAT_PLANAR plane **bytes** at the engine output
/// rate (the monitor's resampler is created with `from.format =
/// AUDIO_FORMAT_FLOAT_PLANAR`, S-065-R24 step 11).
pub struct AudioInput<'a> {
    /// C `audio_data->frames`.
    pub frames: u32,
    /// C `audio_data->data[]` — one slice per plane (FLOAT_PLANAR bytes).
    pub planes: &'a [&'a [u8]],
    /// C `audio_data->timestamp` (ns) — unused by this backend (kept for
    /// the shared callback shape).
    pub timestamp: u64,
}

/// The source-side state the CoreAudio backend reads (see the module
/// docs).
pub struct SourceState {
    /// C `source->user_volume` (read per playback packet, S-065-R26).
    user_volume: f32,
    /// C `source->activate_refs` (data is skipped while 0, S-065-R26).
    activate_refs: u32,
    /// C `source->info.output_flags & OBS_SOURCE_DO_NOT_SELF_MONITOR` (512).
    do_not_self_monitor: bool,
    /// C the source's `device_id` setting (read for the feedback-loop
    /// check, S-065-R24 step 5; `None` = no setting → no match).
    settings_device_id: Option<String>,
    /// The registered capture callback's param (C's callback `param` — the
    /// monitor).
    cap_monitor: Option<NonNull<CoreAudioMonitor>>,
    /// C `obs_source_add_audio_capture_callback` calls.
    cap_adds: u32,
    /// C `obs_source_remove_audio_capture_callback` calls — unconditional
    /// (the S-065 §2 shape: the free routine removes even for a monitor
    /// that never added one — osx has no ignore guard on free, R29).
    cap_removes: u32,
    /// The registered pause callback's param.
    pause_monitor: Option<NonNull<CoreAudioMonitor>>,
    /// C `obs_source_add_audio_pause_callback` calls.
    pause_adds: u32,
    /// C `obs_source_remove_audio_pause_callback` calls.
    pause_removes: u32,
}

impl SourceState {
    /// A fresh source (the engine-typical defaults: volume 1.0,
    /// activate_refs 1).
    pub fn new() -> Self {
        Self {
            user_volume: 1.0,
            activate_refs: 1,
            do_not_self_monitor: false,
            settings_device_id: None,
            cap_monitor: None,
            cap_adds: 0,
            cap_removes: 0,
            pause_monitor: None,
            pause_adds: 0,
            pause_removes: 0,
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

    /// Set the `device_id` setting (C the source's settings; `None` =
    /// absent).
    pub fn set_settings_device_id(&mut self, device_id: Option<&str>) {
        self.settings_device_id = device_id.map(str::to_owned);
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

    /// Whether the source has a registered pause callback.
    pub fn has_pause_callback(&self) -> bool {
        self.pause_monitor.is_some()
    }

    /// Pause-callback adds so far.
    pub fn pause_adds(&self) -> u32 {
        self.pause_adds
    }

    /// Pause-callback removes so far.
    pub fn pause_removes(&self) -> u32 {
        self.pause_removes
    }

    /// Fire the registered capture callback (the engine fires a source's
    /// capture callbacks when it renders audio; `muted` is passed through
    /// but ignored by the monitor — S-065 §2).
    pub fn feed(&self, audio: &AudioInput<'_>) {
        if let Some(monitor) = self.cap_monitor {
            // SAFETY: `cap_monitor` was registered by the monitor's
            // init_final while `self` was alive (the module-docs lifetime
            // invariant); the callback runs synchronously and does not
            // touch the registration itself.
            unsafe { crate::output::on_audio_playback(monitor.as_ptr(), self, audio, false) };
        }
    }

    /// Fire the registered pause callback (the engine fires a source's
    /// pause callbacks when the source pauses — C `on_audio_pause`,
    /// S-065-R25: the queued monitor audio is discarded).
    pub fn pause(&self) {
        if let Some(monitor) = self.pause_monitor {
            // SAFETY: as above, for the pause callback.
            unsafe { crate::output::on_audio_pause(monitor.as_ptr()) };
        }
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

    /// C `obs_source_add_audio_capture_callback(source, on_audio_playback,
    /// monitor)`.
    pub(crate) fn add_capture_callback(&mut self, monitor: &mut CoreAudioMonitor) {
        self.cap_monitor = Some(NonNull::from(monitor));
        self.cap_adds += 1;
    }

    /// C `obs_source_add_audio_pause_callback(source, on_audio_pause,
    /// monitor)`.
    pub(crate) fn add_pause_callback(&mut self, monitor: &mut CoreAudioMonitor) {
        self.pause_monitor = Some(NonNull::from(monitor));
        self.pause_adds += 1;
    }

    /// C `obs_source_remove_audio_capture_callback` — **unconditional**
    /// (the S-065 §2 shape: the free routine removes even for a monitor
    /// that never added one — osx has no ignore guard on free, R29; the
    /// engine port counts the call either way).
    pub(crate) fn remove_capture_callback(&mut self) {
        self.cap_monitor = None;
        self.cap_removes += 1;
    }

    /// C `obs_source_remove_audio_pause_callback` — unconditional (above).
    pub(crate) fn remove_pause_callback(&mut self) {
        self.pause_monitor = None;
        self.pause_removes += 1;
    }
}

impl Default for SourceState {
    fn default() -> Self {
        Self::new()
    }
}

impl obs_audio_monitor::Source for SourceState {}
