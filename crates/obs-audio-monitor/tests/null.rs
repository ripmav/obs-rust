//! The null-backend reconciliation tests (P2-15.4, S-065 §3 / S-065-R01):
//! each of the six backend functions pinned against the C reference
//! `libobs/audio-monitoring/null/null-audio-monitoring.c` (35 lines) — the
//! runtime fallback whose semantics are the contract.
//!
//! Reconciliation outcome (the P2-15.4 diff of the C against the P2-15.1
//! test-double implementation): **equivalent** — no behavioural change was
//! needed; the implementation was promoted from the crate's test module to
//! the public [`null`] module (placement only — the trait interface is
//! untouched). See `docs/tests/obs-audio-monitor-null.md`.

use obs_audio_monitor::null::{NullBackend, NullMonitor};
use obs_audio_monitor::{DeviceEnumFn, MonitorBackend, Source};

/// C `bool obs_audio_monitoring_available(void) { return false; }`
/// (S-065-R01).
#[test]
fn available_is_false() {
    assert!(!NullBackend::is_available());
}

/// C `void obs_enum_audio_monitoring_devices(cb, data)` — the body only
/// `UNUSED_PARAMETER`s both arguments: it delivers **nothing**, whatever
/// the callback would return (S-065-R01).
#[test]
fn enum_devices_delivers_nothing() {
    for stop in [true, false] {
        let mut calls = 0usize;
        let cb: DeviceEnumFn<'_> = &mut |_name, _id| {
            calls += 1;
            stop
        };
        NullBackend::enum_devices(cb);
        assert_eq!(
            calls, 0,
            "the null backend must never invoke the callback (stop={stop})"
        );
    }
}

/// C `struct audio_monitor *audio_monitor_create(obs_source_t *source)` —
/// `UNUSED_PARAMETER(source); return NULL;` (S-065-R01): no monitor is
/// ever created, whatever the source.
#[test]
fn create_returns_none() {
    assert!(NullBackend::create(&NullMonitor).is_none());
}

/// C `void audio_monitor_reset(struct audio_monitor *monitor)` —
/// `UNUSED_PARAMETER(monitor);`: a no-op for **any** pointer (S-065-R01).
#[test]
fn reset_is_a_no_op() {
    let mut monitor = NullMonitor;
    NullBackend::reset(&mut monitor, &NullMonitor);
    // No state to observe: the monitor is still usable / destroyable.
    NullBackend::destroy(Some(&mut monitor));
}

/// C `void audio_monitor_destroy(struct audio_monitor *monitor)` —
/// `UNUSED_PARAMETER(monitor);`: a no-op for **any** pointer, including a
/// non-NULL **foreign** one (the engine only destroys monitors it created,
/// but the reference accepts anything — S-065-R01 / S-065 §3).
#[test]
fn destroy_is_a_no_op_for_any_pointer() {
    let mut monitor = NullMonitor;
    NullBackend::destroy(Some(&mut monitor)); // foreign-pointer shape
    NullBackend::destroy(None); // the shared contract's NULL no-op
    // The value is untouched — still a valid monitor afterwards.
    NullBackend::destroy(Some(&mut monitor));
}

/// C `bool devices_match(const char *id1, const char *id2)` —
/// `UNUSED_PARAMETER` both; `return false;` (S-065-R01): false for
/// **every** argument pair, including two `"default"`s (which the real
/// backends would resolve to matching ids — S-065 §4.2/§5.1) and two
/// equal ids.
#[test]
fn devices_match_is_always_false() {
    assert!(!NullBackend::devices_match(None, None));
    assert!(!NullBackend::devices_match(Some("default"), None));
    assert!(!NullBackend::devices_match(None, Some("default")));
    assert!(!NullBackend::devices_match(
        Some("default"),
        Some("default")
    ));
    assert!(!NullBackend::devices_match(
        Some("same-uid"),
        Some("same-uid")
    ));
}

/// The null backend satisfies the trait contract with no state, no
/// logging and no thread (S-065 §3): the whole surface is exercised above
/// through the trait's own method names — this pins that the `Source`
/// marker is implementable by the null monitor (C's `source` argument is
/// simply unused).
#[test]
fn null_monitor_is_a_source() {
    fn takes_source(_: &impl Source) {}
    takes_source(&NullMonitor);
}
