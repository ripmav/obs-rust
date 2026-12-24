//! obs-audio-monitor-wasapi: the WASAPI audio-monitoring backend (P2-15.3,
//! spec S-065 §4) — the Rust port of the C `libobs/audio-monitoring/win32/`
//! sources behind the merged [`MonitorBackend`] contract (P2-15.1).
//!
//! # What this is
//!
//! C's libobs links exactly one audio-monitoring backend at build time; the
//! win32 one (Windows) monitors playback by rendering a source's audio to a
//! WASAPI shared-mode render endpoint. This crate ports the four C sources:
//!
//! | C file (`libobs/audio-monitoring/win32/`) | Rust |
//! | ------------------------------------------ | ---- |
//! | `wasapi-output.c` (463)                     | [`output`] — [`WasapiMonitor`] (C `struct audio_monitor`), the create/reset/destroy lifecycle, the init sequence, the playback path + the A/V delay loop, the reconnect teardown |
//! | `wasapi-enum-devices.c` (174)               | [`enumerate`] — [`WasapiBackend::enum_devices`] + [`enumerate::get_default_id`] / [`enumerate::devices_match`] |
//! | `wasapi-monitoring-available.c` (6)         | [`WasapiBackend::is_available`] (here) |
//! | `wasapi-output.h` (22)                      | the KSAUDIO speaker-mask constants ([`device`]) + the `safe_release` shape ([`ffi::release`]); `KSAUDIO_SPEAKER_SURROUND_AVUTIL` (defined but unused in the C) is dropped (S-065 §9 open question 2) |
//!
//! The backend is driven through [`WasapiBackend::create`] /
//! [`WasapiBackend::reset`] / [`WasapiBackend::destroy`] (the C
//! `audio_monitor_*` trio) with a [`SourceState`] (the source-side inputs,
//! the P2-13 fake-source pattern — the real `obs_source_t` lands with the
//! engine port, P4-05) and [`AudioInput`] (the capture-callback audio
//! delivery). The engine inputs the backend reads (the monitoring device id,
//! the engine output format, the resampler factory, the monitor registry)
//! live in the [`engine`] mirror — C reads them from `obs->audio`; the
//! engine port replaces the mirror with the real reads.
//!
//! # Platform gating
//!
//! The WASAPI implementation is `#[cfg(windows)]`; the crate compiles on
//! all three CI OSes — on the others [`WasapiBackend`] is a stub whose
//! [`is_available`](MonitorBackend::is_available) is `false`,
//! [`enum_devices`](MonitorBackend::enum_devices) delivers nothing and the
//! lifecycle no-ops (mirroring the null backend's semantics, S-065-R01 — C
//! compiles exactly one backend per platform; there is no WASAPI on
//! Linux/macOS). The pure-logic modules ([`delay`] — the A/V delay state
//! machine, [`device`] — the id-matching + speaker-layout negotiation,
//! [`log`] — the §4.6 line builders) are portable and tested on every
//! platform; the COM path itself is CI-verified (the windows job compiles
//! it — no Windows hardware here; the "plays a tone" Done-when is the
//! user's manual gate, S-065 §8).
//!
//! # COM / FFI (ADR 0005)
//!
//! Raw COM vtable FFI over `extern "system"` declarations ([`ffi`]) — **no
//! `windows` crate** (ADR 0005 rule 4: stdlib first; the orchestrator's
//! design note for this subtask). The vtable layouts mirror the IDL method
//! order; only the slots this backend calls are declared. The C reference
//! never calls `CoInitializeEx` — libobs does at startup (`initialize_com`,
//! obs-windows.c); the port mirrors that: **the caller (the engine port)
//! owns COM initialization on the calling thread**.
//!
//! # The `MonitorBackend` surface (and its one limitation)
//!
//! [`WasapiBackend`] implements [`MonitorBackend`]:
//! [`is_available`](MonitorBackend::is_available) /
//! [`enum_devices`](MonitorBackend::enum_devices) /
//! [`devices_match`](MonitorBackend::devices_match) /
//! [`destroy`](MonitorBackend::destroy) are full ports. The trait's
//! [`create`](MonitorBackend::create) / [`reset`](MonitorBackend::reset)
//! take the opaque `Source` marker — the P2-15.1 contract defers the real
//! source type ("arrives with the engine port") — so those two forwarders
//! cannot read the source inputs (S-065 §4.2) the C backend reads at
//! create/reset time and report the no-monitoring-device failure until the
//! engine port lands; the source-driven lifecycle is
//! [`WasapiBackend::create`] / [`WasapiBackend::reset`] (see the impl docs
//! + the P2-15.2 precedent).
//!
//! # Reference quirks (S-065 §6)
//!
//! - **Q-1** (no log on ignore mode): kept — ignore mode logs nothing
//!   (unlike PulseAudio's "Prevented feedback-loop").
//! - **Q-2** (double `Stop` in the reconnect teardown): kept —
//!   [`output::free_for_reconnect`] calls `client->Stop()` twice, as the C
//!   does (the spec allows dropping the second with no observable change;
//!   the port keeps it).
//! - **Q-3** (dead fields): `lowest_audio_offset` / `delay_size` are
//!   deleted (the spec's "Required: the port MAY delete them").
//! - **Q-4** (the NULL-only device-id check): kept — only a NULL
//!   monitoring id fails at R07 step 2; an **empty** id proceeds to
//!   `GetDevice` (which fails, logged there).
//! - **Q-7** (GetBuffer failure = full reconnect): kept — the reconnect
//!   path is the backend's only error recovery.
//! - **Q-9** (the copied SRWLOCK): resolved by construction — the port's
//!   `Mutex` is re-initialized per struct; no lock object is ever copied
//!   (observable behaviour unchanged).
//! - **Q-10** (the extensible cast): the `dwChannelMask` read is guarded on
//!   `wFormatTag == WAVE_FORMAT_EXTENSIBLE` — the documented deviation
//!   (the C's unconditional `WAVEFORMATEXTENSIBLE` cast reads past a plain
//!   `WAVEFORMATEX` allocation; see [`device::mix_format_speakers`]).
//! - **D-none**: unlike the PulseAudio backend, the C win32 backend has no
//!   reference *defects* in S-065 §6 (its reset is already "safe on
//!   failure", R14) — the quirks above are all the port reproduces.
//!
//! # Testing
//!
//! The pure-logic surface (the A/V delay state machine —
//! [`delay`], the id-matching + negotiation tables — [`device`], the §4.6
//! log lines — [`log`], the non-Windows stub) is covered by
//! `tests/contract.rs` + `tests/delay.rs`, runnable on every platform. The
//! COM path (enumeration, init, playback) is CI-verified — the windows job
//! compiles it; no Windows hardware exists here, so the "plays a tone"
//! Done-when (S-065 §8) is the user's manual gate. See
//! `docs/tests/obs-audio-monitor-wasapi-contract.md` +
//! `docs/tests/obs-audio-monitor-wasapi-delay.md`.

#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod enumerate;
// `pub` (windows-only): the integration tests pin the vtable slot offsets
// against this module with `core::offset_of!` (tests/contract.rs).
#[cfg(windows)]
pub mod ffi;
#[cfg(windows)]
mod output;
#[cfg(windows)]
mod source;

pub mod delay;
pub mod device;
pub mod log;

#[cfg(windows)]
pub use engine::{
    ResamplerFactory, monitor_count, reset, set_monitoring_device, set_output_format,
    set_resampler_factory,
};
pub use log::{InitError, prefix, set_log_handler};
#[cfg(windows)]
pub use output::WasapiMonitor;
#[cfg(windows)]
pub use source::{AudioInput, SourceState};

use obs_audio_monitor::{DeviceEnumFn, MonitorBackend, Source};

/// The WASAPI backend (C's six backend functions — see the crate docs for
/// the C-file map). On Windows the full port; on the other OSes the stub
/// (available `false`, nothing delivered, lifecycle no-ops).
pub struct WasapiBackend;

/// The stub monitor (the non-Windows WASAPI backend has no monitors — the
/// lifecycle no-ops, S-065-R01 semantics).
#[cfg(not(windows))]
pub struct WasapiMonitor;

#[cfg(windows)]
impl MonitorBackend for WasapiBackend {
    type Monitor = WasapiMonitor;

    fn is_available() -> bool {
        // C `wasapi-monitoring-available.c`: true (S-065-R02).
        enumerate::is_available()
    }

    fn enum_devices(cb: DeviceEnumFn<'_>) {
        // C `obs_enum_audio_monitoring_devices`
        // (wasapi-enum-devices.c, S-065-R03/R04): the active render
        // endpoints as (friendly name, id) pairs, in system order; a false
        // return stops the delivery. Enumeration failures deliver nothing
        // and log nothing (R03); per-device COM failures are skipped
        // silently (R04).
        enumerate::enum_devices(cb)
    }

    fn devices_match(id1: Option<&str>, id2: Option<&str>) -> bool {
        // C `devices_match` (S-065-R06): the "default" resolution through
        // the COM default endpoint (R05) + the direct id comparison (no
        // `.monitor` suffix — unlike PulseAudio).
        enumerate::devices_match(id1, id2)
    }

    fn create(_source: &impl Source) -> Option<WasapiMonitor> {
        // The trait's `Source` is an opaque marker until the engine port
        // (P4-05) lands with the real source type + accessors (S-065 §4.2)
        // — the P2-15.1 contract defers it here. The source-driven
        // lifecycle is [`WasapiBackend::create`], which reads the source
        // inputs through [`SourceState`]; this forwarder cannot read them
        // through the opaque marker, so it returns `None` — the
        // no-monitoring-device outcome C would hit at its first step
        // (S-065-R07 step 2), though without its "No device ID set" warn
        // (the opaque marker cannot carry the source name the R08 prefix
        // needs) — until the engine port wires the real source type. See
        // the crate docs + the P2-15.2 precedent.
        None
    }

    fn reset(_monitor: &mut WasapiMonitor, _source: &impl Source) {
        // Same limitation as [`create`](MonitorBackend::create): the
        // re-init needs the source inputs the opaque marker cannot carry —
        // use [`WasapiBackend::reset`]. No-op until the engine port lands.
    }

    fn destroy(monitor: Option<&mut WasapiMonitor>) {
        WasapiBackend::destroy(monitor);
    }
}

#[cfg(not(windows))]
impl MonitorBackend for WasapiBackend {
    type Monitor = WasapiMonitor;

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

    fn create(_source: &impl Source) -> Option<WasapiMonitor> {
        None
    }

    fn reset(_monitor: &mut WasapiMonitor, _source: &impl Source) {}

    fn destroy(_monitor: Option<&mut WasapiMonitor>) {}
}
