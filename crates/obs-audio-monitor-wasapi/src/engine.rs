//! The engine-state mirror (C `obs->audio`) the WASAPI backend reads.
//!
//! C reads the monitoring device id, the engine output format and the
//! monitor list from the `obs` core; the Rust source/engine types land with
//! the engine port (P4-05), so until then this crate owns the mirror (the
//! P2-15.2 decision the `MonitorBackend` docs defer here — the pulse backend
//! landed the same shape). The engine port replaces these setters with the
//! real `obs->audio` reads.
//!
//! The resampler is a **seam**, not an implementation (S-065 §4: only the
//! monitor logic around the resampler is specified): C calls the
//! libobs-global `audio_resampler_create`; the port calls the factory
//! installed here. With no factory (the default — no real resampler exists
//! in this crate's universe yet) the monitor creation fails with the C's
//! silent resampler-failure path (S-065-R08 step 6: no log, `false`). The
//! engine port installs the real one (P2-06.2).

use std::sync::{Mutex, atomic::AtomicUsize};

use obs_media_io::enums::{ResampleInfo, SpeakerLayout};
use obs_media_io::resampler::{Resampler, ResamplerError};

/// C `audio_resampler_create(dst, src)` — the factory seam (dst first, as
/// in C; see `obs_media_io::resampler`).
pub type ResamplerFactory =
    fn(&ResampleInfo, &ResampleInfo) -> Result<Box<dyn Resampler>, ResamplerError>;

struct EngineState {
    /// C `obs->audio.monitoring_device_id` — `None` (C's NULL) means "no
    /// monitoring device": the monitor creation fails at its first step
    /// (S-065-R07 step 2 — with the "No device ID set" warn, unlike
    /// PulseAudio's silent fail).
    monitoring_device_id: Option<String>,
    /// C `audio_output_get_info(obs->audio.audio)->samples_per_sec`.
    output_rate: u32,
    /// C `audio_output_get_info(obs->audio.audio)->speakers`.
    output_speakers: SpeakerLayout,
    resampler_factory: Option<ResamplerFactory>,
    /// C `obs->audio.monitors` (guarded by `monitoring_mutex` in C).
    monitors: Vec<usize>,
}

static ENGINE: Mutex<EngineState> = Mutex::new(EngineState {
    monitoring_device_id: None,
    // The defaults mirror the pulse backend's mirror (the engine-typical
    // 48 kHz stereo); the engine port sets the real values.
    output_rate: 48000,
    output_speakers: SpeakerLayout::Stereo,
    resampler_factory: None,
    monitors: Vec::new(),
});

/// Monitor ids (the registry keys; C uses the heap pointer as the identity).
static NEXT_MONITOR_ID: AtomicUsize = AtomicUsize::new(0);

fn engine() -> std::sync::MutexGuard<'static, EngineState> {
    ENGINE.lock().expect("engine state mutex poisoned")
}

/// Set the monitoring device id (C `obs->audio.monitoring_device_id`;
/// `None` = C's NULL).
pub fn set_monitoring_device(id: Option<&str>) {
    engine().monitoring_device_id = id.map(str::to_owned);
}

/// Set the engine output format (C `audio_output_get_info(...)`).
pub fn set_output_format(rate: u32, speakers: SpeakerLayout) {
    let mut e = engine();
    e.output_rate = rate;
    e.output_speakers = speakers;
}

/// Install (or remove, with `None`) the resampler factory.
pub fn set_resampler_factory(factory: Option<ResamplerFactory>) {
    engine().resampler_factory = factory;
}

/// Number of registered monitors (C `obs->audio.monitors.num`).
pub fn monitor_count() -> usize {
    engine().monitors.len()
}

/// Reset the mirror to its defaults and clear the monitor registry (test
/// isolation: the C reads this state from the `obs` core singleton, which
/// the test harness resets per script; the engine port replaces this mirror
/// and with it this reset).
pub fn reset() {
    let mut e = engine();
    e.monitoring_device_id = None;
    e.output_rate = 48000;
    e.output_speakers = SpeakerLayout::Stereo;
    e.resampler_factory = None;
    e.monitors.clear();
}

pub(crate) fn monitoring_device_id() -> Option<String> {
    engine().monitoring_device_id.clone()
}

pub(crate) fn output_info() -> (u32, SpeakerLayout) {
    let e = engine();
    (e.output_rate, e.output_speakers)
}

/// C `audio_resampler_create(&to, &from)` — `None` on failure (C's NULL) or
/// when no factory is installed.
pub(crate) fn create_resampler(
    to: &ResampleInfo,
    from: &ResampleInfo,
) -> Option<Box<dyn Resampler>> {
    // Statement temporary: the `MutexGuard` from `engine()` drops at the
    // end of this `let` statement — in EVERY edition (a `let`-statement
    // temporary always drops at the statement end), so the factory call
    // below runs WITHOUT the engine lock held — a factory that reads
    // engine state cannot deadlock. (Contrast `log::warn`'s `if let`: there
    // the guard's drop at the SCRUTINEE end — not the block end — is the
    // edition-2024 rule; two different mechanisms, same "do not hoist"
    // conclusion.)
    let factory = engine().resampler_factory;
    match factory {
        Some(factory) => factory(to, from).ok(),
        None => None,
    }
}

/// Register a fresh monitor (C `da_push_back(obs->audio.monitors, &out)`);
/// returns its registry id.
pub(crate) fn register_monitor() -> usize {
    let id = NEXT_MONITOR_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    engine().monitors.push(id);
    id
}

/// Erase a monitor from the registry (C `da_erase_item`).
pub(crate) fn unregister_monitor(id: usize) {
    engine().monitors.retain(|&registered| registered != id);
}
