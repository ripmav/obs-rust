//! obs-audio-monitor-coreaudio: the CoreAudio audio-monitoring backend
//! (P2-15.4, spec S-065 §5) — the Rust port of the C
//! `libobs/audio-monitoring/osx/` sources behind the merged
//! [`MonitorBackend`] contract (P2-15.1).
//!
//! # What this is
//!
//! C's libobs links exactly one audio-monitoring backend at build time; the
//! osx one (macOS) monitors playback by rendering a source's audio through
//! an AudioToolbox `AudioQueue` on the (system- or user-)chosen output
//! device. This crate ports the four C sources:
//!
//! | C file (`libobs/audio-monitoring/osx/`) | Rust |
//! | ---------------------------------------- | ---- |
//! | `coreaudio-output.c` (322)                | [`output`] — [`CoreAudioMonitor`] (C `struct audio_monitor`), the create/reset/destroy lifecycle, the init sequence, the playback + buffer-completion + pause paths; the queue bookkeeping itself is the portable [`buffering`] state machine |
//! | `coreaudio-enum-devices.c` (226)          | [`enumerate`] — [`CoreAudioBackend::enum_devices`] + the `"default"` / desktop-default resolvers + [`devices_match`] |
//! | `coreaudio-monitoring-available.c` (6)    | [`CoreAudioBackend::is_available`] (here) |
//! | `mac-helpers.h` (13)                      | [`log`] — the `success(stat, call)` line builders + the log sink |
//!
//! The backend is driven through [`CoreAudioBackend::create`] /
//! [`CoreAudioBackend::reset`] / [`CoreAudioBackend::destroy`] (the C
//! `audio_monitor_*` trio) with a [`SourceState`] (the source-side inputs,
//! the P2-13 fake-source pattern — the real `obs_source_t` lands with the
//! engine port, P4-05) and [`AudioInput`] (the capture-callback audio
//! delivery). The engine inputs the backend reads (the monitoring device
//! id, the engine output format, the resampler factory, the monitor
//! registry) live in the [`engine`] mirror — C reads them from
//! `obs->audio`; the engine port replaces the mirror with the real reads.
//!
//! # Platform gating
//!
//! The CoreAudio implementation is `#[cfg(target_os = "macos")]`; the
//! crate compiles on every platform — elsewhere [`CoreAudioBackend`] is a
//! stub whose [`is_available`](MonitorBackend::is_available) is `false`,
//! [`enum_devices`](MonitorBackend::enum_devices) delivers nothing and the
//! lifecycle no-ops (mirroring the null backend's semantics, S-065-R01 —
//! C compiles exactly one backend per platform; there is no CoreAudio on
//! Linux/Windows). The pure-logic modules ([`device`] — the id-matching /
//! virtual-device / ASBD / buffer-size rules, [`buffering`] — the queue
//! bookkeeping state machine, [`log`] — the line builders) are portable
//! and tested on every platform; the CoreAudio path itself is verified by
//! the macOS CI job (link + compile; no macOS hardware here — the
//! "compile and play on macOS" Done-when is CI + the user's manual gate,
//! S-065 §8).
//!
//! # CoreAudio / FFI (ADR 0005)
//!
//! Raw C-API FFI over `extern "C"` declarations ([`ffi`]) — **no**
//! `coreaudio-sys` / `core-foundation` / `core-audio-types` crates
//! (ADR 0005 rule 4: stdlib first; the orchestrator's design note for this
//! subtask). Only the calls the C reference makes are declared; the
//! frameworks (`CoreAudio`, `AudioToolbox`, `CoreFoundation`) are named on
//! the link line via `#[link]` (the wasapi backend's `ole32` precedent).
//!
//! # The `MonitorBackend` surface (and its one limitation)
//!
//! [`CoreAudioBackend`] implements [`MonitorBackend`]:
//! [`is_available`](MonitorBackend::is_available) /
//! [`enum_devices`](MonitorBackend::enum_devices) /
//! [`devices_match`](MonitorBackend::devices_match) /
//! [`destroy`](MonitorBackend::destroy) are full ports. The trait's
//! [`create`](MonitorBackend::create) / [`reset`](MonitorBackend::reset)
//! take the opaque `Source` marker — the P2-15.1 contract defers the real
//! source type ("arrives with the engine port") — so those two forwarders
//! cannot read the source inputs (S-065 §5.2) the C backend reads at
//! create/reset time and report the no-monitoring-device failure until the
//! engine port lands; the source-driven lifecycle is
//! [`CoreAudioBackend::create`] / [`CoreAudioBackend::reset`] (see the impl
//! docs + the P2-15.2/.3 precedent).
//!
//! The Apple-only extra export `get_desktop_default_id`
//! (S-065-R23, called by `obs_source_audio_output_capture_device_changed`,
//! obs-source.c:434) is [`enumerate::get_desktop_default_id`], re-exported
//! here.
//!
//! # Reference quirks (S-065 §6)
//!
//! - **Q-1** (no log on ignore mode): kept — the feedback-loop check logs
//!   nothing (R24 step 5).
//! - **Q-4** (the empty-string device-id check): kept — `None` **or the
//!   empty string** fails the init, silently (the WASAPI NULL-only check
//!   is a different backend's contract).
//! - **Q-5** (name-based `devices_match`): kept — two ids match iff their
//!   devices share a **name** (different devices sharing a name match; a
//!   renamed device stops matching its saved id).
//! - **Q-6** (the virtual-device list): kept verbatim — the hard-coded,
//!   case-insensitive substring set matched against the **uid**
//!   ([`device::VIRTUAL_DEVICE_SUBSTRINGS`]).
//! - **Q-8** (the `AudioStreamBasicDescription` log text): kept byte-exact
//!   (the `success` macro's `call` argument is the descriptor variable
//!   name, not a call name).
//! - **D-1** (the `fill_buffer` stall): the port keeps the C's
//!   stop-and-continue shape but **drops new audio** after an enqueue
//!   failure instead of growing `new_data` unboundedly — the documented
//!   deviation the spec requires ([`buffering`]).
//! - **D-2** (the reset race): the port serialises reset against the
//!   playback/completion callbacks through the monitor's state mutex —
//!   the documented deviation the spec requires ([`output`]).
//! - **RT (C-parity, not met — house-wide):** the playback/completion paths
//!   allocate per call and take a blocking state mutex; the C reference has
//!   the same shape (deque growth + `pthread_mutex`). The audio-thread RT
//!   rule binds at the engine port (P4-05); the port matches the C, it does
//!   not improve on it.
//!
//! # Testing
//!
//! The pure-logic surface (the id-matching + virtual-device rules —
//! [`device`], the queue bookkeeping — [`buffering`], the log lines —
//! [`log`], the non-macOS stub) is covered by `tests/contract.rs` +
//! `tests/buffering.rs`, runnable on every platform. The CoreAudio path
//! (enumeration, init, playback) is CI-verified — the macOS job compiles
//! it; no macOS hardware exists here, so the "play on macOS" Done-when
//! (S-065 §8) is the user's manual gate. See
//! `docs/tests/obs-audio-monitor-coreaudio-contract.md` +
//! `docs/tests/obs-audio-monitor-coreaudio-buffering.md`.

#[cfg(target_os = "macos")]
mod engine;
#[cfg(target_os = "macos")]
mod enumerate;
#[cfg(target_os = "macos")]
mod ffi;
#[cfg(target_os = "macos")]
mod output;
#[cfg(target_os = "macos")]
mod source;

pub mod buffering;
pub mod device;
pub mod log;

#[cfg(target_os = "macos")]
pub use engine::{
    ResamplerFactory, monitor_count, reset, set_monitoring_device, set_output_format,
    set_resampler_factory,
};
#[cfg(target_os = "macos")]
pub use enumerate::get_desktop_default_id;
pub use log::set_log_handler;
#[cfg(target_os = "macos")]
pub use output::CoreAudioMonitor;
#[cfg(target_os = "macos")]
pub use source::{AudioInput, SourceState};

use obs_audio_monitor::{DeviceEnumFn, MonitorBackend, Source};

/// The CoreAudio backend (C's six backend functions — see the crate docs
/// for the C-file map). On macOS the full port; on the other OSes the
/// stub (available `false`, nothing delivered, lifecycle no-ops).
pub struct CoreAudioBackend;

/// The stub monitor (the non-macOS CoreAudio backend has no monitors —
/// the lifecycle no-ops, S-065-R01 semantics).
#[cfg(not(target_os = "macos"))]
pub struct CoreAudioMonitor;

#[cfg(target_os = "macos")]
impl MonitorBackend for CoreAudioBackend {
    type Monitor = CoreAudioMonitor;

    fn is_available() -> bool {
        // C `coreaudio-monitoring-available.c`: true (S-065-R17).
        enumerate::is_available()
    }

    fn enum_devices(cb: DeviceEnumFn<'_>) {
        // C `obs_enum_audio_monitoring_devices`
        // (coreaudio-enum-devices.c, S-065-R20): the render-capable
        // devices (`allow_inputs = false`), in system order, as (name,
        // uid) pairs; a false return stops the delivery. Per-device
        // failures are logged (mac-helpers.h) and skipped.
        enumerate::enum_devices(cb)
    }

    fn devices_match(id1: Option<&str>, id2: Option<&str>) -> bool {
        // C `devices_match` (S-065-R22): the "default" resolution through
        // `kAudioHardwarePropertyDefaultOutputDevice` (R21) + the
        // **name**-based comparison (Q-5 — unlike WASAPI's id
        // comparison).
        enumerate::devices_match(id1, id2)
    }

    fn create(_source: &impl Source) -> Option<CoreAudioMonitor> {
        // The trait's `Source` is an opaque marker until the engine port
        // (P4-05) lands with the real source type + accessors (S-065 §5.2)
        // — the P2-15.1 contract defers it here. The source-driven
        // lifecycle is [`CoreAudioBackend::create`], which reads the
        // source inputs through [`SourceState`]; this forwarder cannot
        // read them through the opaque marker, so it returns `None` — the
        // no-monitoring-device outcome C would hit at its uid check
        // (S-065-R24 step 4, silently — Q-4) — until the engine port
        // wires the real source type. See the crate docs + the
        // P2-15.2/.3 precedent.
        None
    }

    fn reset(_monitor: &mut CoreAudioMonitor, _source: &impl Source) {
        // Same limitation as [`create`](MonitorBackend::create): the
        // re-init needs the source inputs the opaque marker cannot carry —
        // use [`CoreAudioBackend::reset`]. No-op until the engine port
        // lands.
    }

    fn destroy(monitor: Option<&mut CoreAudioMonitor>) {
        CoreAudioBackend::destroy(monitor);
    }
}

#[cfg(not(target_os = "macos"))]
impl MonitorBackend for CoreAudioBackend {
    type Monitor = CoreAudioMonitor;

    fn is_available() -> bool {
        // The stub mirrors the null backend (S-065-R01): no monitoring
        // backend on this platform.
        false
    }

    fn enum_devices(_cb: DeviceEnumFn<'_>) {
        // Delivers nothing (the null backend's shape).
    }

    fn devices_match(_id1: Option<&str>, _id2: Option<&str>) -> bool {
        false
    }

    fn create(_source: &impl Source) -> Option<CoreAudioMonitor> {
        None
    }

    fn reset(_monitor: &mut CoreAudioMonitor, _source: &impl Source) {}

    fn destroy(_monitor: Option<&mut CoreAudioMonitor>) {}
}
