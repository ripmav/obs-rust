//! obs-audio-monitor-pulse: the PulseAudio audio-monitoring backend (P2-15.2,
//! spec S-055 §7) — the Rust port of the C `libobs/audio-monitoring/pulse/`
//! sources behind the merged [`MonitorBackend`] contract (P2-15.1).
//!
//! # What this is
//!
//! C's libobs links exactly one audio-monitoring backend at build time; the
//! PulseAudio one (Linux) monitors playback by rendering a source's audio to a
//! sink. This crate ports the five C sources:
//!
//! | C file (`libobs/audio-monitoring/pulse/`) | Rust |
//! | ------------------------------------------ | ---- |
//! | `pulseaudio-wrapper.c` / `.h` (389 + 212) | [`wrapper`] — the refcounted threaded-mainloop/context + the blocking queries + [`wrapper::get_default_id`] / [`wrapper::devices_match`] |
//! | `pulseaudio-output.c` (528)               | [`output`] — [`PulseMonitor`] (C `struct audio_monitor`), the create/reset/destroy lifecycle, the playback path, the format negotiation |
//! | `pulseaudio-enum-devices.c` (31)          | [`PulseBackend::enum_devices`] (here) |
//! | `pulseaudio-monitoring-available.c` (6)   | [`PulseBackend::is_available`] (here) |
//!
//! The backend is driven through [`PulseBackend::create`] /
//! [`PulseBackend::reset`] / [`PulseBackend::destroy`] (the C
//! `audio_monitor_*` trio) with a [`SourceState`] (the source-side inputs,
//! the P2-13 fake-source pattern — the real `obs_source_t` lands with the
//! engine port, P4-05) and [`AudioInput`] (the capture-callback audio
//! delivery). The engine inputs the backend reads (the monitoring device id,
//! the engine output format, the resampler factory, the monitor registry) live
//! in the [`engine`] mirror — C reads them from `obs->audio`; the engine port
//! replaces the mirror with the real reads.
//!
//! # Platform gating
//!
//! The pulse implementation is `#[cfg(target_os = "linux")]` (the house
//! precedent: obs-util's `os_sys`); the crate compiles on all three CI OSes —
//! on the others [`PulseBackend`] is a stub whose [`is_available`](MonitorBackend::
//! is_available) is `false`, [`enum_devices`] delivers nothing and the
//! lifecycle no-ops (mirroring the null backend's semantics, S-065-R01 — C
//! compiles exactly one backend per platform; there is no PulseAudio on
//! Windows/macOS). `build.rs` links the system libpulse via `pkg-config` on
//! Linux only (ADR 0005 rule 5 — no network in build.rs; `libpulse-dev` is in
//! the conformance package list, `docs/rust-rewrite/BUILDING.md`).
//!
//! # The `MonitorBackend` surface (and its one limitation)
//!
//! [`PulseBackend`] implements [`MonitorBackend`]: [`is_available`](MonitorBackend::
//! is_available) / [`enum_devices`](MonitorBackend::enum_devices) /
//! [`devices_match`](MonitorBackend::devices_match) /
//! [`destroy`](MonitorBackend::destroy) are full ports. The trait's
//! [`create`](MonitorBackend::create) / [`reset`](MonitorBackend::reset) take
//! the opaque `Source` marker — the P2-15.1 contract defers the real source
//! type ("arrives with the engine port") — so those two forwarders cannot read
//! the source inputs (S-055 §7.3) the C backend reads at create/reset time
//! and report the no-monitoring-device failure until the engine port lands;
//! the source-driven lifecycle is [`PulseBackend::create`] /
//! [`PulseBackend::reset`] (see the impl docs + the P2-15.2 report).
//!
//! # Reference defects (S-055 §8)
//!
//! - **D-2** (refcount wrap on a failed create): fixed — the free routine only
//!   unrefs what [`wrapper::init`] initialized, so a failed create leaves the
//!   counter untouched and monitoring keeps working afterwards.
//! - **D-3** (dangling pointers after a failed reset): fixed — the free
//!   routine clears all owned state; after a failed reset the monitor is inert
//!   and safe to destroy.
//! - **D-4** (the `%c` "channels not supported" log): the port prints the
//!   numbers instead of raw control characters — the documented deviation
//!   (S-055 §8: "Required: print the numbers").
//! - **Q-3** (unconditional callback removal), **Q-5** (`devices_match`
//!   asymmetry), **Q-6** (the log typos are part of the vector text): ported
//!   as-is (see [`output`]).
//!
//! # Testing
//!
//! The playback path runs against a fake PulseAudio server with the same
//! observable semantics as the C harness's `test/conformance/gen/
//! utilrest_pafake.c` (tests/common/pafake.rs — the same link-time
//! substitution: the test binary's `pa_*` definitions win over the real
//! libpulse; the pure helpers come from the real libpulse, as in C). The C
//! conformance vectors (`test/conformance/scripts/utilrest/pulse_*.script`)
//! stay the C oracle (`run.sh check utilrest` — untouched by this crate);
//! the Rust tests mirror what they pin. See `docs/tests/obs-audio-monitor-pulse-playback.md`
//! and `docs/tests/obs-audio-monitor-pulse-contract.md`.
//!
//! The free routine's lock discipline (the stream teardown must run with the
//! playback lock dropped — C's `pulseaudio_stop_playback` is lock-free) is
//! pinned by a hidden test seam, `playback_lock_free`, probed from the fake
//! server's disconnect hook (`free_teardown_runs_with_playback_lock_dropped`
//! in the contract tests).

#[cfg(target_os = "linux")]
mod engine;
#[cfg(target_os = "linux")]
mod ffi;
#[cfg(target_os = "linux")]
mod log;
#[cfg(target_os = "linux")]
mod output;
#[cfg(target_os = "linux")]
mod source;
#[cfg(target_os = "linux")]
mod wrapper;

#[cfg(target_os = "linux")]
pub use engine::{
    ResamplerFactory, monitor_count, reset, set_monitoring_device, set_output_format,
    set_resampler_factory,
};
#[cfg(target_os = "linux")]
pub use log::{Level, set_log_handler};
#[cfg(target_os = "linux")]
pub use output::{PulseMonitor, playback_lock_free};
#[cfg(target_os = "linux")]
pub use source::{AudioInput, SourceState};

use obs_audio_monitor::{DeviceEnumFn, MonitorBackend, Source};

/// The PulseAudio backend (C's six backend functions — see the crate docs for
/// the C-file map). On Linux the full port; on the other OSes the stub
/// (available `false`, nothing delivered, lifecycle no-ops).
pub struct PulseBackend;

/// The stub monitor (the non-Linux pulse backend has no monitors — the
/// lifecycle no-ops, S-065-R01 semantics).
#[cfg(not(target_os = "linux"))]
pub struct PulseMonitor;

#[cfg(target_os = "linux")]
impl MonitorBackend for PulseBackend {
    type Monitor = PulseMonitor;

    fn is_available() -> bool {
        // C `pulseaudio-monitoring-available.c`: true (S-055 R35).
        true
    }

    fn enum_devices(cb: DeviceEnumFn<'_>) {
        // C `obs_enum_audio_monitoring_devices` (pulseaudio-enum-devices.c,
        // S-055 R35): init, one sink-list query, unref. Each sink delivers
        // (description, name) in the server's order; a false return stops the
        // delivery (the query still completes). A failed init/query delivers
        // nothing.
        wrapper::init();
        let mut state = EnumState {
            cb: &mut *cb,
            cont: true,
        };
        wrapper::get_sink_info_list(Some(enum_sink_cb), std::ptr::addr_of_mut!(state).cast());
        wrapper::unref();
    }
    fn devices_match(id1: Option<&str>, id2: Option<&str>) -> bool {
        // C `devices_match` (S-055 R34, Q-5) — in the wrapper (it resolves
        // "default" through the server).
        wrapper::devices_match(id1, id2)
    }

    fn create(_source: &impl Source) -> Option<PulseMonitor> {
        // The trait's `Source` is an opaque marker until the engine port
        // (P4-05) lands with the real source type + accessors (S-055 §7.3) —
        // the P2-15.1 contract defers it here. The source-driven lifecycle is
        // [`PulseBackend::create`], which reads the source inputs through
        // [`SourceState`]; this forwarder cannot read them through the opaque
        // marker, so it reports the no-monitoring-device failure C would hit
        // at its first step (S-055 R37 step 1 — `None`, nothing registered,
        // no log, no unref: D-2) until the engine port wires the real source
        // type. See the crate docs + the P2-15.2 report.
        None
    }

    fn reset(_monitor: &mut PulseMonitor, _source: &impl Source) {
        // Same limitation as [`create`](MonitorBackend::create): the re-init
        // needs the source inputs the opaque marker cannot carry — use
        // [`PulseBackend::reset`]. No-op until the engine port lands.
    }

    fn destroy(monitor: Option<&mut PulseMonitor>) {
        PulseBackend::destroy(monitor);
    }
}

/// C `struct enum_cb` (pulseaudio-enum-devices.c) — the enumeration state.
/// `'a` is the lifetime of the caller's callback (the synchronous
/// `enum_devices` call — see the cast in [`enum_sink_cb`]).
#[cfg(target_os = "linux")]
struct EnumState<'a> {
    /// The caller's callback (C `enum_cb.cb` — the `&mut dyn` as a raw
    /// pointer; the query runs synchronously inside the call).
    cb: *mut (dyn FnMut(&str, &str) -> bool + 'a),
    /// C `enum_cb.cont` — false stops the delivery (the query still
    /// completes).
    cont: bool,
}

/// C `pulseaudio_output_info` — the sink-list callback of
/// [`PulseBackend::enum_devices`].
#[cfg(target_os = "linux")]
unsafe extern "C" fn enum_sink_cb(
    _c: *mut ffi::PaContext,
    i: *const ffi::PaSinkInfo,
    eol: std::os::raw::c_int,
    ud: *mut std::os::raw::c_void,
) {
    // SAFETY: `ud` is the `EnumState<'a>` of the synchronous `enum_devices`
    // call. The lifetime parameter is phantom in the layout, so the cast to
    // `'static` is layout-identical, and the state (and its callback) is
    // alive for the duration of the synchronous query.
    let state = unsafe { &mut *(ud.cast::<EnumState<'static>>()) };
    // C: `if (eol != 0) goto skip;` — only the per-sink calls deliver (the
    // terminating call and the error call do not).
    if eol == 0 && state.cont {
        // SAFETY: `i` is the sink info libpulse just delivered.
        let info = unsafe { &*i };
        // C: ecb->cb(ecb->data, i->description, i->name) — (description, name).
        let description = output::cstr_or_null(info.description);
        let name = output::cstr_or_null(info.name);
        // SAFETY: `state.cb` is the caller's callback, alive for the
        // synchronous call.
        state.cont = unsafe { (*state.cb)(&description, &name) };
    }
    wrapper::mainloop::signal(0);
}

#[cfg(not(target_os = "linux"))]
impl MonitorBackend for PulseBackend {
    type Monitor = PulseMonitor;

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

    fn create(_source: &impl Source) -> Option<PulseMonitor> {
        None
    }

    fn reset(_monitor: &mut PulseMonitor, _source: &impl Source) {}

    fn destroy(_monitor: Option<&mut PulseMonitor>) {}
}
