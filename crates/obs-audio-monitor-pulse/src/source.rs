//! The source-side inputs the pulse backend reads (C: `obs_source_t` + the
//! `obs_source_*` accessors, S-055 §7.3).
//!
//! The real source type lands with the engine port (P4-05) — the
//! `MonitorBackend` docs defer it here — so until then this crate carries the
//! source side as plain state: the P2-13 fake-source pattern
//! (`obs-audio-mix::source::Source`). [`SourceState`] owns the per-source
//! fields the backend reads (name, user volume, activate refs, the
//! do-not-self-monitor flag, the `device_id` setting) plus the capture-callback
//! registration the monitor performs (C `obs_source_add/remove_audio_capture_
//! callback`; the harness stand-in is `utilrest_stubs.c`'s `cap_cb`/
//! `cap_param`/`ur_cap_adds`/`ur_cap_removes`).
//!
//! # Lifetime invariant (as in C)
//!
//! A registered monitor's capture callback points back at the [`SourceState`]
//! (and vice versa — C's `monitor->source` / the callback's `param`). Both
//! must outlive the registration: destroy the monitor (or reset it) before
//! dropping the source. The engine port owns the real object lifetimes.

use std::ptr::NonNull;

use crate::output::PulseMonitor;

/// The audio delivery the monitor's capture callback receives (C `struct
/// audio_data`, audio-io.h — the monitor reads `frames` + the plane pointers;
/// `timestamp` is unused by the backend).
///
/// The planes are the FLOAT_PLANAR plane **bytes** at the engine output rate
/// (the monitor's resampler is created with `from.format =
/// AUDIO_FORMAT_FLOAT_PLANAR`, S-055 R37 step 8 — C passes `audio_data->data`
/// as `const uint8_t *const input[]` and the resampler reinterprets per its
/// src geometry).
pub struct AudioInput<'a> {
    /// C `audio_data->frames`.
    pub frames: u32,
    /// C `audio_data->data[]` — one slice per plane (FLOAT_PLANAR bytes).
    pub planes: &'a [&'a [u8]],
}

/// The source-side state the pulse backend reads (see the module docs).
pub struct SourceState {
    /// C `obs_source_get_name` (the stream is named after the source).
    name: String,
    /// C `source->user_volume` (read per playback packet, S-055 R39).
    user_volume: f32,
    /// C `source->activate_refs` (data is skipped while 0, S-055 R39).
    activate_refs: u32,
    /// C `source->info.output_flags & OBS_SOURCE_DO_NOT_SELF_MONITOR` (512).
    do_not_self_monitor: bool,
    /// C the source's `device_id` setting (read for the feedback-loop check,
    /// S-055 R37 step 2; `None` = no setting → no match).
    settings_device_id: Option<String>,
    /// The registered capture callback's param (C's `cap_param` — the monitor).
    cap_monitor: Option<NonNull<PulseMonitor>>,
    /// C `ur_cap_adds` (`obs_source_add_audio_capture_callback` calls).
    cap_adds: u32,
    /// C `ur_cap_removes` (`obs_source_remove_audio_capture_callback` calls —
    /// unconditional, the Q-3 quirk).
    cap_removes: u32,
}

impl SourceState {
    /// A fresh source (the conformance harness defaults: volume 1.0,
    /// activate_refs 1 — `utilrest_runner.c`'s `srcs[]` init).
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            user_volume: 1.0,
            activate_refs: 1,
            do_not_self_monitor: false,
            settings_device_id: None,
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

    /// Whether the source has a registered capture callback (C `ur_have_cb`).
    pub fn has_capture_callback(&self) -> bool {
        self.cap_monitor.is_some()
    }

    /// Capture-callback adds so far (C `ur_cap_adds`).
    pub fn capture_adds(&self) -> u32 {
        self.cap_adds
    }

    /// Capture-callback removes so far (C `ur_cap_removes`).
    pub fn capture_removes(&self) -> u32 {
        self.cap_removes
    }

    /// Fire the registered capture callback (C `ur_feed`: the engine fires a
    /// source's capture callbacks when it renders audio; `muted` is passed
    /// through but ignored by the monitor — S-055 R39).
    pub fn feed(&self, audio: &AudioInput<'_>) {
        if let Some(mut monitor) = self.cap_monitor {
            // SAFETY: `cap_monitor` was registered by the monitor's
            // init_final while `self` was alive (the module-docs lifetime
            // invariant); the callback runs synchronously and does not touch
            // the registration itself.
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

    /// C `obs_source_add_audio_capture_callback(source, on_audio_playback,
    /// monitor)`.
    pub(crate) fn add_audio_capture_callback(&mut self, monitor: &mut PulseMonitor) {
        self.cap_monitor = Some(NonNull::from(monitor));
        self.cap_adds += 1;
    }

    /// C `obs_source_remove_audio_capture_callback` — **unconditional** (the
    /// Q-3 quirk: the free routine removes even for a monitor that never
    /// added one; the harness counts the call either way).
    pub(crate) fn remove_audio_capture_callback(&mut self) {
        self.cap_monitor = None;
        self.cap_removes += 1;
    }
}

impl obs_audio_monitor::Source for SourceState {}
