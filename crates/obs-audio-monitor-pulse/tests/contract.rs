//! The contract tests: the Rust mirror of the remaining utilrest pulse
//! vectors — `pulse_monitor_refcount_defect` (D-2), `pulse_monitor_errors`
//! (the create failure paths), `pulse_monitor_lifecycle` (feedback prevention,
//! reset, destroy; D-3), `pulse_default_match` (get_default_id /
//! devices_match) and `pulse_enum` (availability + enumeration).
//!
//! Where a vector pins the **defective** C behaviour (refcount_defect: the
//! wrapped refcount makes later monitoring run against a NULL mainloop), the
//! test pins the **required** behaviour the spec mandates instead (S-055 §8:
//! "failed create must leave the counter untouched and later monitoring must
//! work") — the vector's own comment states it.
//!
//! Mechanism + fidelity: `tests/common/pafake.rs`.

// Linux-only: the pulse backend stubs elsewhere (available() == false), so
// these tests drive the real backend on Linux only (the obs-util
// tests/os_time.rs `#![cfg(unix)]` precedent).
#![cfg(target_os = "linux")]

mod common;

use common::pafake::{self, PaEvent};
use obs_audio_monitor::MonitorBackend;
use obs_audio_monitor_pulse::{
    PulseBackend, PulseMonitor, SourceState, playback_lock_free, set_monitoring_device,
};

/// The vectors' `mon_play` input (planar float, L=v R=-v).
fn tone(v0: f32, step: f32, frames: u32) -> Vec<Vec<u8>> {
    let mut l = Vec::with_capacity(frames as usize);
    let mut v = v0;
    for _ in 0..frames {
        l.push(v);
        v += step;
    }
    let r: Vec<f32> = l.iter().map(|x| -x).collect();
    pafake::float_planes(&[&l, &r])
}

fn logs_contain(logs: &[String], line: &str) {
    assert!(
        logs.iter().any(|l| l == line),
        "missing log {line:?} in {logs:#?}"
    );
}

// ------------------------------------------------- pulse_monitor_refcount_defect

#[test]
fn refcount_defect_fixed() {
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);

    // No monitoring device: the create fails at its first step — before any
    // pulse init. The C defect unrefs anyway (the unsigned counter wraps);
    // the port leaves the counter untouched (D-2).
    set_monitoring_device(None);
    let mut source = SourceState::new("src");
    assert!(PulseBackend::create(&mut source).is_none());
    assert_eq!(obs_audio_monitor_pulse::monitor_count(), 0);
    // Q-3: the failed create still removed the (never-added) callback.
    assert_eq!(source.capture_removes(), 1);
    assert_eq!(source.capture_adds(), 0);
    let stats = pafake::stats();
    assert_eq!(
        (
            stats.loops_created,
            stats.loops_freed,
            stats.contexts_created,
            stats.contexts_freed,
            stats.null_mainloop_calls
        ),
        (0, 0, 0, 0, 0),
        "the failed create touched nothing (D-2): {stats:?}"
    );

    // The required behaviour: monitoring + enumeration work afterwards (the
    // defective C reports no sink and counts NULL-mainloop calls here).
    set_monitoring_device(Some("alsa_output.a"));
    let collected = std::cell::RefCell::new(Vec::new());
    PulseBackend::enum_devices(&mut |desc, name| {
        collected
            .borrow_mut()
            .push((desc.to_owned(), name.to_owned()));
        true
    });
    assert_eq!(
        *collected.borrow(),
        vec![("A".to_owned(), "alsa_output.a".to_owned())]
    );
    let stats = pafake::stats();
    assert_eq!(
        (
            stats.loops_created,
            stats.loops_freed,
            stats.contexts_created,
            stats.contexts_freed,
            stats.null_mainloop_calls
        ),
        (1, 1, 1, 1, 0),
        "enumeration works after the failed create: {stats:?}"
    );
}

// ------------------------------------------------------- pulse_monitor_errors

#[test]
fn create_failure_paths() {
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
    pafake::add_sink("bad_rate", "", "s16", 0, 2);
    let mut source = SourceState::new("src");

    // 1. unknown sink: the by-name query errors (eol < 0) -> format INVALID.
    set_monitoring_device(Some("no_such_sink"));
    assert!(PulseBackend::create(&mut source).is_none());
    let logs = pafake::log_lines();
    logs_contain(&logs, "info pulse-am: Server name: 'pulse 16.1'");
    logs_contain(
        &logs,
        "error pulse-am: An error occurred while getting the source info!",
    );
    assert_eq!(source.capture_removes(), 1);

    // 2. invalid sample spec (rate 0).
    set_monitoring_device(Some("bad_rate"));
    assert!(PulseBackend::create(&mut source).is_none());
    let logs = pafake::log_lines();
    logs_contain(
        &logs,
        "info pulse-am: Audio format: s16le, 0 Hz, 2 channels",
    );
    logs_contain(&logs, "error pulse-am: Sample spec is not valid");
    assert_eq!(source.capture_removes(), 2);

    // 3. the server cannot start the info operations.
    set_monitoring_device(Some("alsa_output.a"));
    pafake::set_ops_fail(true);
    assert!(PulseBackend::create(&mut source).is_none());
    logs_contain(
        &pafake::log_lines(),
        "error pulse-am: Unable to get server info !",
    );
    pafake::set_ops_fail(false);
    assert_eq!(source.capture_removes(), 3);

    // 4. resampler creation fails.
    pafake::set_resampler_fail(true);
    assert!(PulseBackend::create(&mut source).is_none());
    let logs = pafake::log_lines();
    logs_contain(
        &logs,
        "info pulse-am: Audio format: float32le, 48000 Hz, 2 channels",
    );
    logs_contain(
        &logs,
        "warning pulse-am: audio_monitor_init: Failed to create resampler",
    );
    pafake::set_resampler_fail(false);
    assert_eq!(source.capture_removes(), 4);

    // 5. stream cannot be created.
    pafake::set_stream_new_fails(true);
    assert!(PulseBackend::create(&mut source).is_none());
    logs_contain(
        &pafake::log_lines(),
        "error pulse-am: Unable to create stream",
    );
    pafake::set_stream_new_fails(false);
    assert_eq!(source.capture_removes(), 5);

    // 6. connect fails: the stream is stopped again, then create fails.
    pafake::set_connect_ret(-1);
    assert!(PulseBackend::create(&mut source).is_none());
    let events = pafake::events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, PaEvent::StreamNew { .. })),
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, PaEvent::StreamConnect { .. })),
        "{events:?}"
    );
    let text: String = events
        .iter()
        .map(|e| format!("{e:?}"))
        .collect::<Vec<_>>()
        .join("|");
    assert!(
        text.contains("Disconnect") && text.contains("StreamUnref"),
        "stopped again: {text}"
    );
    let logs = pafake::log_lines();
    logs_contain(
        &logs,
        "info pulse-am: Stopped Monitoring in 'alsa_output.a'",
    );
    logs_contain(&logs, "info pulse-am: Got 0 packets with 0 frames");
    logs_contain(&logs, "error pulse-am: Unable to connect to stream");
    pafake::set_connect_ret(0);
    assert_eq!(source.capture_removes(), 6);

    // 7. context never becomes ready: get_server_info fails.
    pafake::set_connect_fails(true);
    assert!(PulseBackend::create(&mut source).is_none());
    logs_contain(
        &pafake::log_lines(),
        "error pulse-am: Unable to get server info !",
    );
    pafake::set_connect_fails(false);
    assert_eq!(source.capture_removes(), 7);

    // all balanced: every mainloop/context created was freed (no NULL calls).
    let stats = pafake::stats();
    assert_eq!(
        (
            stats.loops_created,
            stats.loops_freed,
            stats.contexts_created,
            stats.contexts_freed,
            stats.null_mainloop_calls
        ),
        (7, 7, 7, 7, 0),
        "every failed create balanced its init: {stats:?}"
    );

    // and a normal create still works afterwards.
    let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");
    assert_eq!(obs_audio_monitor_pulse::monitor_count(), 1);
    assert_eq!(source.capture_adds(), 1);
    PulseBackend::destroy(Some(&mut monitor));
    let stats = pafake::stats();
    assert_eq!((stats.loops_created, stats.loops_freed), (8, 8));
}

// ------------------------------------------------------ pulse_monitor_lifecycle

#[test]
fn feedback_loop_ignore_mode() {
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
    set_monitoring_device(Some("alsa_output.a"));

    // DO_NOT_SELF_MONITOR + the setting is the monitor of the monitoring
    // output: ignore mode — registered, no callback, no pulse init.
    let mut source = SourceState::new("src");
    source.set_do_not_self_monitor(true);
    source.set_settings_device_id(Some("alsa_output.a.monitor"));
    let mut monitor = PulseBackend::create(&mut source).expect("ignore-mode create succeeds");
    assert_eq!(obs_audio_monitor_pulse::monitor_count(), 1);
    assert!(
        !source.has_capture_callback(),
        "ignore mode adds no callback"
    );
    logs_contain(
        &pafake::log_lines(),
        "info pulse-am: Prevented feedback-loop in 'alsa_output.a.monitor'",
    );
    let stats = pafake::stats();
    assert_eq!(
        (stats.loops_created, stats.contexts_created),
        (0, 0),
        "ignore mode never inits pulse: {stats:?}"
    );
    PulseBackend::destroy(Some(&mut monitor));
    assert_eq!(obs_audio_monitor_pulse::monitor_count(), 0);
}

#[test]
fn feedback_loop_default_setting_resolved() {
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
    set_monitoring_device(Some("alsa_output.a"));

    // the setting "default" resolves through the server's default sink —
    // devices_match resolves it (which runs its own init/unref cycle, as in C).
    let mut source = SourceState::new("src");
    source.set_do_not_self_monitor(true);
    source.set_settings_device_id(Some("default"));
    let mut monitor = PulseBackend::create(&mut source).expect("ignore-mode create succeeds");
    assert!(!source.has_capture_callback());
    logs_contain(
        &pafake::log_lines(),
        "info pulse-am: Prevented feedback-loop in 'default'",
    );
    // the devices_match default resolution created + freed one context.
    let stats = pafake::stats();
    assert_eq!(
        (stats.loops_created, stats.loops_freed),
        (1, 1),
        "{stats:?}"
    );
    PulseBackend::destroy(Some(&mut monitor));
}

#[test]
fn feedback_loop_non_matching_or_no_flag_is_a_real_monitor() {
    // a different device: a real monitor.
    {
        let _guard = pafake::setup();
        pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
        pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
        pafake::add_sink("alsa_output.b", "B", "s16", 48000, 2);
        set_monitoring_device(Some("alsa_output.a"));
        let mut source = SourceState::new("src");
        source.set_do_not_self_monitor(true);
        source.set_settings_device_id(Some("alsa_output.b.monitor"));
        let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");
        assert!(source.has_capture_callback());
        assert!(
            !pafake::log_lines()
                .iter()
                .any(|l| l.contains("Prevented feedback-loop"))
        );
        PulseBackend::destroy(Some(&mut monitor));
    }
    // without the flag the setting is not consulted.
    {
        let _guard = pafake::setup();
        pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
        pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
        set_monitoring_device(Some("alsa_output.a"));
        let mut source = SourceState::new("src");
        source.set_settings_device_id(Some("alsa_output.a.monitor"));
        let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");
        assert!(source.has_capture_callback());
        assert!(
            !pafake::log_lines()
                .iter()
                .any(|l| l.contains("Prevented feedback-loop"))
        );
        PulseBackend::destroy(Some(&mut monitor));
    }
}

#[test]
fn reset_restarts_on_new_device() {
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
    pafake::add_sink("alsa_output.b", "B", "s16", 48000, 2);

    // monitoring device "default" -> alsa_output.a.
    set_monitoring_device(Some("default"));
    let mut source = SourceState::new("src");
    let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");
    logs_contain(
        &pafake::log_lines(),
        "info pulse-am: Started Monitoring in 'alsa_output.a'",
    );

    // reset after the monitoring device changed: the old stream stops, the
    // new one starts on the new device (s16 48 kHz stereo -> tlength 4800).
    set_monitoring_device(Some("alsa_output.b"));
    PulseBackend::reset(&mut monitor, &mut source);
    let events = pafake::events();
    let text: String = events
        .iter()
        .map(|e| format!("{e:?}"))
        .collect::<Vec<_>>()
        .join("|");
    assert!(
        text.contains("Disconnect") && text.contains("StreamUnref"),
        "old stream stopped: {text}"
    );
    assert!(
        events.iter().any(|e| matches!(e, PaEvent::StreamConnect { dev, tlength: 4800, .. } if dev == "alsa_output.b")),
        "new stream on the new device: {events:?}"
    );
    assert!(source.has_capture_callback(), "reset re-adds the callback");

    // playback on the reset monitor (s16: L=0.25 -> 8191 = 0x1fff LE ff1f).
    let planes = tone(0.25, 0.0, 1200);
    pafake::feed(&source, 1200, &planes);
    let writes = pafake::writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].len(), 4800);
    assert_eq!(&writes[0][..4], &[0xff, 0x1f, 0x01, 0xe0]);

    PulseBackend::destroy(Some(&mut monitor));
    assert_eq!(obs_audio_monitor_pulse::monitor_count(), 0);
    // the stop sequence logs the packet/frame counters (destroy -> free).
    logs_contain(
        &pafake::log_lines(),
        "info pulse-am: Got 1 packets with 1200 frames",
    );
}

#[test]
fn failed_reset_leaves_monitor_inert_and_safe_to_destroy() {
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
    set_monitoring_device(Some("alsa_output.a"));
    let mut source = SourceState::new("src");
    let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");

    // reset when the new device cannot be set up: the old monitor is torn
    // down (its capture callback is gone); the re-init fails.
    set_monitoring_device(Some("no_such_sink"));
    PulseBackend::reset(&mut monitor, &mut source);
    assert!(
        !source.has_capture_callback(),
        "the old callback is gone (cb=0)"
    );
    logs_contain(
        &pafake::log_lines(),
        "error pulse-am: An error occurred while getting the source info!",
    );
    assert_eq!(
        obs_audio_monitor_pulse::monitor_count(),
        1,
        "the monitor stays in the registry"
    );

    // D-3 required behaviour: the monitor is inert and **safe to destroy**
    // (the C double-frees its dangling device/resampler here — the script
    // therefore does not destroy it; the port can).
    PulseBackend::destroy(Some(&mut monitor));
    assert_eq!(obs_audio_monitor_pulse::monitor_count(), 0);

    // every init was balanced (no NULL-mainloop calls).
    let stats = pafake::stats();
    assert_eq!(stats.null_mainloop_calls, 0);
    assert_eq!(stats.loops_created, stats.loops_freed);
    assert_eq!(stats.contexts_created, stats.contexts_freed);
}

// ------------------------------------------------------- pulse_default_match

#[test]
fn default_id_resolution() {
    // The monitoring device "default" resolves through the server's default
    // sink name (the NULL/"" resolution — "default" becomes ".monitor" — is
    // pinned by `devices_match_cases`'s missing-default block).
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
    set_monitoring_device(Some("default"));
    let mut source = SourceState::new("src");
    let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");
    logs_contain(
        &pafake::log_lines(),
        "info pulse-am: Started Monitoring in 'alsa_output.a'",
    );
    PulseBackend::destroy(Some(&mut monitor));
}

#[test]
fn devices_match_cases() {
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));

    // (id1 = capture device, id2 = monitoring output): id1 must be the
    // ".monitor" of id2; "default" on either side resolves first.
    let cases: [(Option<&str>, Option<&str>, bool); 11] = [
        (Some("alsa_output.a.monitor"), Some("alsa_output.a"), true),
        (Some("alsa_output.a"), Some("alsa_output.a"), false),
        (Some("alsa_output.b.monitor"), Some("alsa_output.a"), false),
        (Some("default"), Some("alsa_output.a"), true),
        (Some("alsa_output.a.monitor"), Some("default"), true),
        (Some("default"), Some("default"), true),
        (Some("default"), Some("alsa_output.b"), false),
        (Some("alsa_output.b.monitor"), Some("default"), false),
        // NULL on either side: false without touching the server.
        (None, Some("alsa_output.a"), false),
        (Some("alsa_output.a"), None, false),
        (None, None, false),
    ];
    for (id1, id2, expected) in cases {
        assert_eq!(
            PulseBackend::devices_match(id1, id2),
            expected,
            "match({id1:?}, {id2:?})"
        );
    }

    // a missing default name: "default" becomes ".monitor".
    pafake::set_server("pulse", "16.1", None);
    assert!(PulseBackend::devices_match(
        Some(".monitor"),
        Some("default")
    ));
    assert!(PulseBackend::devices_match(
        Some("default"),
        Some("default")
    ));
    assert!(!PulseBackend::devices_match(Some("default"), Some("x")));
}

// --------------------------------------------------------------- pulse_enum

#[test]
fn available_is_true() {
    let _guard = pafake::setup();
    // C `pulseaudio-monitoring-available.c`: always true (S-055 R35).
    assert!(PulseBackend::is_available());
}

#[test]
fn enum_devices_order_and_stop() {
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));

    // no sinks: the callback is never called; the wrapper is still created
    // and torn down.
    let count = std::cell::Cell::new(0usize);
    PulseBackend::enum_devices(&mut |_, _| {
        count.set(count.get() + 1);
        true
    });
    assert_eq!(count.get(), 0);
    let stats = pafake::stats();
    assert_eq!(
        (
            stats.loops_created,
            stats.loops_freed,
            stats.contexts_created,
            stats.contexts_freed
        ),
        (1, 1, 1, 1)
    );

    // three sinks: (description, name) in the server's order.
    pafake::add_sink("alsa_output.a", "Speakers A", "f32", 48000, 2);
    pafake::add_sink("alsa_output.b", "Headphones B", "s16", 44100, 2);
    pafake::add_sink("hdmi.c", "HDMI \"C\"", "s32", 96000, 8);
    let collected = std::cell::RefCell::new(Vec::new());
    PulseBackend::enum_devices(&mut |desc, name| {
        collected
            .borrow_mut()
            .push((desc.to_owned(), name.to_owned()));
        true
    });
    assert_eq!(
        *collected.borrow(),
        vec![
            ("Speakers A".to_owned(), "alsa_output.a".to_owned()),
            ("Headphones B".to_owned(), "alsa_output.b".to_owned()),
            ("HDMI \"C\"".to_owned(), "hdmi.c".to_owned()),
        ]
    );

    // returning false stops the delivery (later sinks are skipped; the query
    // still completes).
    for stop_after in [1usize, 2] {
        let collected = std::cell::RefCell::new(Vec::new());
        PulseBackend::enum_devices(&mut |desc, name| {
            let n = collected.borrow().len() + 1;
            collected
                .borrow_mut()
                .push((desc.to_owned(), name.to_owned()));
            stop_after != n
        });
        assert_eq!(
            collected.borrow().len(),
            stop_after,
            "stop after {stop_after}"
        );
    }
    // every enumeration creates and tears down mainloop + context again.
    let stats = pafake::stats();
    assert_eq!(
        (stats.loops_created, stats.loops_freed),
        (4, 4),
        "{stats:?}"
    );
}

#[test]
fn enum_unreachable_server_and_failed_ops() {
    // the server is unreachable: nothing is reported, nothing crashes; the
    // wrapper is still balanced.
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "Speakers A", "f32", 48000, 2);
    pafake::set_connect_fails(true);
    let count = std::cell::Cell::new(0usize);
    PulseBackend::enum_devices(&mut |_, _| {
        count.set(count.get() + 1);
        true
    });
    assert_eq!(count.get(), 0);
    let stats = pafake::stats();
    assert_eq!(
        (stats.loops_created, stats.loops_freed),
        (1, 1),
        "{stats:?}"
    );

    // operations that cannot be started: nothing reported.
    pafake::set_connect_fails(false);
    pafake::set_ops_fail(true);
    let count = std::cell::Cell::new(0usize);
    PulseBackend::enum_devices(&mut |_, _| {
        count.set(count.get() + 1);
        true
    });
    assert_eq!(count.get(), 0);

    // and enumeration recovers.
    pafake::set_ops_fail(false);
    let count = std::cell::Cell::new(0usize);
    PulseBackend::enum_devices(&mut |_, _| {
        count.set(count.get() + 1);
        true
    });
    assert_eq!(count.get(), 1);
}

#[test]
fn destroy_null_is_a_noop() {
    let _guard = pafake::setup();
    // C `audio_monitor_destroy(NULL)`: a no-op.
    PulseBackend::destroy(None);
    assert_eq!(obs_audio_monitor_pulse::monitor_count(), 0);
}

// --------------------------------------- bug round 1: the free routine's lock discipline

thread_local! {
    /// The teardown-probe result: 0 = the hook never fired, 1 = it fired
    /// with the playback lock HELD (the AB-BA inversion), 2 = it fired with
    /// the lock dropped (the required discipline).
    static TEARDOWN_PROBE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[test]
fn free_teardown_runs_with_playback_lock_dropped() {
    // Bug round 1 (bug 1): `monitor_free` must run the stream teardown
    // (disconnect → write-callback clear → unref) with the playback lock
    // DROPPED — C's `pulseaudio_stop_playback` takes no playback lock, and
    // holding it across the mainloop-locking teardown would invert
    // `do_stream_write`'s mainloop → playback ordering (an AB-BA deadlock
    // the moment the playback path runs on its own thread — P4-05). The
    // fake fires the disconnect hook inside `pa_stream_disconnect`; the hook
    // probes the monitor's playback lock (the `playback_lock_free` seam).
    //
    // A genuine threaded deadlock test is not feasible through the safe API
    // (the monitor/source types are !Send/!Sync and the fake's state is
    // thread-local — see the bug-round report); this probe pins the lock
    // discipline the threaded deadlock hinges on.
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
    set_monitoring_device(Some("alsa_output.a"));
    let mut source = SourceState::new("src");
    let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");

    let monitor_ptr: *const PulseMonitor = &*monitor;
    pafake::set_disconnect_hook(Some(Box::new(move || {
        // SAFETY: the hook runs synchronously inside `monitor_free`'s
        // teardown (single-threaded test; the monitor Box is alive and not
        // moved — the same back-pointer dance `source.rs`'s registration
        // does). The probe only try-locks the playback mutex — well-defined
        // even if the discipline regressed (try_lock on a held mutex is
        // safe).
        let free = unsafe { playback_lock_free(&*monitor_ptr) };
        TEARDOWN_PROBE.set(if free { 2 } else { 1 });
    })));

    PulseBackend::destroy(Some(&mut monitor));
    // The hook holds a pointer into the monitor — drop it before the Box.
    pafake::set_disconnect_hook(None);

    assert_eq!(
        TEARDOWN_PROBE.with(|c| c.get()),
        2,
        "the teardown must run with the playback lock dropped (1 = the lock \n\
         was held — the AB-BA inversion `do_stream_write` would hit)"
    );
    // The discipline fix must not drop cleanup steps: the full stop
    // sequence + the counters still run.
    let text: String = pafake::events()
        .iter()
        .map(|e| format!("{e:?}"))
        .collect::<Vec<_>>()
        .join("|");
    assert!(
        text.contains("Disconnect")
            && text.contains("WriteCallbackSet { set: false }")
            && text.contains("StreamUnref"),
        "the teardown sequence is intact: {text}"
    );
    let logs = pafake::log_lines();
    logs_contain(
        &logs,
        "info pulse-am: Stopped Monitoring in 'alsa_output.a'",
    );
    logs_contain(&logs, "info pulse-am: Got 0 packets with 0 frames");
}

// --------------------------------------- bug round 1: the request-callback shape

thread_local! {
    /// What the fired write callback saw: (stream, nbytes, userdata).
    static CB_SEEN: std::cell::RefCell<
        Option<(*mut std::os::raw::c_void, usize, *mut std::os::raw::c_void)>,
    > = const { std::cell::RefCell::new(None) };
}

/// The 3-param `pa_stream_request_cb_t` shape (stream.h): `(stream,
/// nbytes, userdata)` — the byte count BEFORE the userdata.
unsafe extern "C" fn request_cb(
    s: *mut pafake::FakeStream,
    nbytes: usize,
    ud: *mut std::os::raw::c_void,
) {
    CB_SEEN.with(|c| *c.borrow_mut() = Some((s.cast(), nbytes, ud)));
}

#[test]
fn stream_request_cb_call_shape() {
    // Bug round 1 (bug 3): `pa_stream_request_cb_t` (stream.h) is
    // `void (*)(pa_stream *p, size_t nbytes, void *userdata)` — 3 params,
    // the byte count BEFORE the userdata. The crate's `PaStreamRequestCb`
    // alias is pinned by the `stream_request_cb_shape_matches_c` unit test;
    // this exercises the fake's stored/fired shape (the port itself only
    // ever clears the callback — `None`, as in C — so nothing exercises the
    // shape through the backend today).
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
    set_monitoring_device(Some("alsa_output.a"));
    let mut source = SourceState::new("src");
    let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");
    let stream = pafake::last_stream().expect("the create made a stream");

    CB_SEEN.with(|c| *c.borrow_mut() = None);
    let ud = 0x1234 as *mut std::os::raw::c_void;
    // SAFETY: the fake's setter takes the crate's callback shape (the same
    // `extern "C"` ABI the real `pa_stream_set_write_callback` declares);
    // `stream` is the live fake stream (the monitor owns it — the test
    // fires before destroy).
    unsafe {
        pafake::pa_stream_set_write_callback(stream, Some(request_cb), ud);
    }
    pafake::fire_write_callback(0x2468);

    assert_eq!(
        CB_SEEN.with(|c| *c.borrow()),
        Some((stream.cast(), 0x2468, ud)),
        "the callback receives (stream, nbytes, userdata) — the 3-param C shape"
    );
    PulseBackend::destroy(Some(&mut monitor));
}
