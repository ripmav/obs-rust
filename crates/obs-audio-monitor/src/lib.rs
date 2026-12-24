//! obs-audio-monitor: the audio-monitoring backend contract — the
//! [`MonitorBackend`] trait (P2-15.1).
//!
//! # What this is
//!
//! C's libobs links exactly one audio-monitoring backend at build time; each
//! backend exports the same six functions:
//!
//! ```c
//! bool obs_audio_monitoring_available(void);
//! void obs_enum_audio_monitoring_devices(obs_enum_audio_device_cb cb, void *data);
//! struct audio_monitor *audio_monitor_create(obs_source_t *source);
//! void audio_monitor_reset(struct audio_monitor *monitor);
//! void audio_monitor_destroy(struct audio_monitor *monitor);
//! bool devices_match(const char *id1, const char *id2);
//! ```
//!
//! — the public pair from `libobs/obs.h` (`obs_audio_monitoring_available` /
//! `obs_enum_audio_monitoring_devices`), the engine pair from
//! `libobs/obs-internal.h` (`audio_monitor_create` / `reset` / `destroy`) and
//! the backend-local `devices_match` that `obs_source_audio_output_capture_
//! device_changed` (`libobs/obs-source.c`) and the backends' create/reset
//! paths call to compare device ids.
//!
//! [`MonitorBackend`] pins that contract in Rust so the future per-platform
//! backends implement one shape instead of four ad-hoc ones:
//!
//! | subtask | backend        | crate (future)                 | spec |
//! | --------- | -------------- | ------------------------------ | ---- |
//! | P2-15.2  | PulseAudio     | `obs-audio-monitor-pulse`      | S-055 §7 |
//! | P2-15.3  | WASAPI (win32) | `obs-audio-monitor-wasapi`    | S-065 §4 |
//! | P2-15.4  | CoreAudio (osx)| `obs-audio-monitor-coreaudio` | S-065 §5 |
//! | P2-15.4  | null           | this crate, [`null`]           | S-065 §3 |
//!
//! Each is platform-gated (CMake/CI compile one backend per platform), so
//! none of them can be built or hardware-verified on this host yet. This
//! crate deliberately has **no dependencies** and no per-platform code — it
//! is the contract only. The one implementable-here instance of the shape
//! is the null backend (S-065-R01: every entry point is a no-op / `false` /
//! `None`): C's `libobs/audio-monitoring/null/null-audio-monitoring.c`
//! (35 lines) is ported in place as the [`null`] module (the P2-15.4
//! reconciliation — the runtime fallback whose semantics are the contract;
//! see the module docs + `docs/tests/obs-audio-monitor-null.md`). It
//! doubles as the reference test double exercised in [`tests`] below.
//!
//! # Design notes (C → Rust)
//!
//! - **Device ids** stay `&str` (UTF-8, as libobs normalises them; the
//!   platform UTF-8 conversion is S-023's job inside each backend). The
//!   pseudo-id `"default"` means "the current default render endpoint";
//!   `Option`/empty means "no monitoring" (S-065 §1).
//! - **The monitor handle is opaque**: `S` is the backend's own monitor
//!   state (in C, `struct audio_monitor`). The trait never exposes it.
//! - **Registration with the engine is the backend's job, not the trait's.**
//!   In C, `audio_monitor_create` pushes the new monitor into
//!   `obs->audio.monitors` under `monitoring_mutex` (S-055 R36, S-065 §2)
//!   and `audio_monitor_destroy` erases it again (R43). Whether that list
//!   lives in a shared engine type or inside each backend crate is a P2-15.2+
//!   decision; the trait pins only the per-monitor lifecycle.
//! - **`destroy` takes `Option<&mut S>`** so the C "destroy(NULL) is a no-op"
//!   shape (S-055 R43, S-065 §2) is representable; the reference null
//!   backend even no-ops on non-NULL foreign pointers (S-065-R01).
//! - **Callback removal in free is unconditional** when a source is set, even
//!   for a monitor that never added them (S-065 §2, the S-055 Q-3 quirk) —
//!   implementers must not guard it on "did we add one".
//! - **`muted` is ignored**: the monitor plays regardless of source mute
//!   (S-055 R39, S-065 §2).

/// Enumeration callback for [`MonitorBackend::enum_devices`].
///
/// Mirrors C's `obs_enum_audio_device_cb` (`libobs/obs.h`): receives
/// `(name, id)` per device; returning `false` stops the enumeration (the
/// backend delivers no further devices; whether the underlying query still
/// runs to completion is backend-internal — S-055 R35).
pub type DeviceEnumFn<'a> = &'a mut dyn FnMut(&str, &str) -> bool;

/// The audio-monitoring backend contract (P2-15.1).
///
/// One implementation per platform backend (see the crate docs for the
/// subtask → crate map). `S` is the backend's opaque per-monitor state —
/// C's `struct audio_monitor` — and stays opaque to the trait.
///
/// The lifecycle invariants every backend must keep (pinned from S-055 §7.3
/// and S-065 §2, which restate the shared contract):
///
/// - [`create`](MonitorBackend::create): initialise a local (possibly stack)
///   monitor struct; on failure free whatever the partial init allocated and
///   return `None` — nothing is registered. On success register with the
///   engine (under the monitoring mutex in C) and, unless the monitor is in
///   "ignore" mode, add the source's audio-capture callback.
/// - **Ignore mode**: a source with the do-not-self-monitor flag whose own
///   `device_id` setting matches the monitoring device id (via
///   [`devices_match`](MonitorBackend::devices_match)) is created with
///   `ignore = true`: no stream, no callbacks (S-055 R37 step 2). A missing
///   `device_id` setting is `None` → no match.
/// - [`reset`](MonitorBackend::reset): run the free routine on the *existing*
///   struct, then initialise a fresh struct for the same source; on success
///   replace the old state and re-add the capture callback; on failure free
///   the new struct and leave the old one as is (S-055 R44, D-3).
/// - [`destroy`](MonitorBackend::destroy): `None` is a no-op; otherwise run
///   the free routine, erase the monitor from the engine list and free it
///   (S-055 R43). The free routine removes the capture callback
///   *unconditionally* when a source is set (S-065 §2 / S-055 Q-3).
pub trait MonitorBackend {
    /// The backend's opaque per-monitor state (C's `struct audio_monitor`).
    type Monitor;

    /// `obs_audio_monitoring_available` — does this platform have any
    /// monitoring backend? (The null backend answers `false`, S-065-R01;
    /// PulseAudio `true`, S-055 R35; WASAPI `true`, S-065-R02.)
    fn is_available() -> bool;

    /// `obs_enum_audio_monitoring_devices` — deliver the monitoring devices
    /// as `(name, id)` pairs to `cb`, in the backend's enumeration order
    /// (PulseAudio: sink order, S-055 R35; WASAPI: `IMMDeviceEnumerator`
    /// active render endpoints, S-065-R03). If `cb` returns `false`, stop
    /// delivering. Enumeration failures (no server / no enumerator) deliver
    /// nothing and log nothing extra (S-055 R35, S-065-R03/R04).
    fn enum_devices(cb: DeviceEnumFn<'_>) -> ();

    /// `devices_match` — do two device ids refer to the same endpoint?
    ///
    /// The `"default"` pseudo-id resolves to the current default endpoint
    /// first (S-055 R34, S-065: both ids are resolved when `"default"`).
    /// PulseAudio additionally appends `.monitor` to both sides, so a
    /// *capture* device id matches the monitoring *output* id iff it is that
    /// output's `.monitor` (S-055 Q-5); WASAPI compares the resolved
    /// endpoint ids (S-065-R06); CoreAudio compares the device **names**
    /// (S-065-R22/Q-5 — its C `devices_match` is name-based). `None` (C's
    /// `NULL`) on either side never matches. The engine calls this both from the backends' create path
    /// (ignore mode) and from
    /// `obs_source_audio_output_capture_device_changed`
    /// (`libobs/obs-source.c`); on macOS the engine resolves `"default"` to
    /// the *desktop* default id before calling (`get_desktop_default_id`).
    fn devices_match(id1: Option<&str>, id2: Option<&str>) -> bool;

    /// `audio_monitor_create` — create a monitor for `source` (C passes the
    /// `obs_source_t`; the Rust source type arrives with the engine port).
    ///
    /// Returns `None` on failure with nothing registered (S-055 R36); on
    /// success the monitor is registered with the engine and (unless ignore
    /// mode) its audio-capture callback is added. The engine inputs the
    /// backend reads are: the monitoring device id (`None` = fail, no log),
    /// the engine output format, the source's user volume and the
    /// do-not-self-monitor flag (S-055 §7.3).
    fn create(source: &impl Source) -> Option<Self::Monitor>;

    /// `audio_monitor_reset` — re-run the free routine on the existing
    /// monitor and re-initialise it for the same source; on failure keep the
    /// old state (S-055 R44).
    fn reset(monitor: &mut Self::Monitor, source: &impl Source) -> ();

    /// `audio_monitor_destroy` — `None` is a no-op (S-055 R43); otherwise
    /// free the monitor's resources and erase it from the engine list.
    fn destroy(monitor: Option<&mut Self::Monitor>) -> ();
}

/// Placeholder for C's `obs_source_t` parameter of `audio_monitor_create` /
/// `reset` (the monitor's owning source).
///
/// The real source type (and the settings/user-volume/flag accessors the
/// backends read from it, S-055 §7.3) lands with the engine port; the trait
/// keeps the parameter abstract so the contract can be pinned now. Backends
/// consume this via the [`create`](MonitorBackend::create) /
/// [`reset`](MonitorBackend::reset) bounds; the type exists so the bound is
/// nameable in signatures and docs.
pub trait Source {}

/// The null backend (S-065 §3) — the port of C
/// `libobs/audio-monitoring/null/null-audio-monitoring.c` (35 lines).
///
/// C's libobs links this backend where no real monitoring backend is
/// wanted (Linux without PulseAudio, BSD, and CI smoke builds — S-055
/// §9); it is the runtime **fallback**, so its semantics are the contract.
/// The P2-15.4 reconciliation found the P2-15.1 test-double
/// implementation-equivalent to the C — no behavioural change was needed;
/// it is promoted here (implementation placement only — the trait
/// interface is untouched) so the contract is public and testable from
/// integration tests (`tests/null.rs`).
pub mod null {
    use crate::{DeviceEnumFn, MonitorBackend, Source};

    /// The null backend: every entry point is a no-op / `false` /
    /// `None` (S-065-R01) — no state, no logging, no thread.
    pub struct NullBackend;

    /// The null monitor (C's `audio_monitor_create` returns NULL, so no
    /// monitor value ever exists — the unit type is the shape's carrier).
    pub struct NullMonitor;

    impl Source for NullMonitor {}

    impl MonitorBackend for NullBackend {
        type Monitor = NullMonitor;

        fn is_available() -> bool {
            // C `obs_audio_monitoring_available`: false (S-065-R01).
            false
        }

        fn enum_devices(_cb: DeviceEnumFn<'_>) {
            // C `obs_enum_audio_monitoring_devices`: delivers nothing;
            // the arguments are unused (S-065-R01).
        }

        fn devices_match(_id1: Option<&str>, _id2: Option<&str>) -> bool {
            // C `devices_match`: false for **any** arguments (S-065-R01).
            false
        }

        fn create(_source: &impl Source) -> Option<NullMonitor> {
            // C `audio_monitor_create`: NULL (S-065-R01).
            None
        }

        fn reset(_monitor: &mut NullMonitor, _source: &impl Source) {
            // C `audio_monitor_reset`: no-op for **any** pointer,
            // including non-NULL (S-065-R01).
        }

        fn destroy(_monitor: Option<&mut NullMonitor>) {
            // C `audio_monitor_destroy`: no-op for **any** pointer —
            // including a non-NULL foreign one (the engine only destroys
            // monitors it created, but the reference accepts anything;
            // S-065-R01).
        }
    }
}

#[cfg(test)]
mod tests {
    use super::null::{NullBackend, NullMonitor};
    use super::*;

    #[test]
    fn null_backend_is_unavailable_and_no_ops() {
        assert!(!NullBackend::is_available());
        assert!(!NullBackend::devices_match(None, None));
        assert!(!NullBackend::devices_match(
            Some("default"),
            Some("default")
        ));
        assert!(NullBackend::create(&NullMonitor).is_none());
        let mut monitor = NullMonitor;
        NullBackend::reset(&mut monitor, &NullMonitor);
        NullBackend::destroy(Some(&mut monitor));
        NullBackend::destroy(None);
    }

    #[test]
    fn enum_devices_delivers_nothing_and_stops_cleanly() {
        let mut calls = 0usize;
        NullBackend::enum_devices(&mut |_name, _id| {
            calls += 1;
            true
        });
        assert_eq!(calls, 0, "the null backend must never deliver a device");
    }
}
