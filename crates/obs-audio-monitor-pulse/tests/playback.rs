//! The playback-path tests (acceptance criterion (b)): the Rust mirror of the
//! utilrest pulse playback vectors (`pulse_monitor_basic`,
//! `pulse_monitor_write`, `pulse_monitor_formats`, `pulse_monitor_volume`).
//!
//! The expected bytes are the **vector literals** (verified by hand against
//! the C reference's conversion chain: the fake resampler's float→format
//! conversion + `process_volume`), not recomputed — so these tests pin the
//! same observable sink writes the C vectors pin. The `s32`/`f32` format
//! vectors truncate their write log at 24 bytes; the tails here follow the
//! same conversion (frame 3 = 0.5 → exact in every format).
//!
//! Mechanism + fidelity: `tests/common/pafake.rs`.

// Linux-only: the pulse backend stubs elsewhere (available() == false), so
// these tests drive the real backend on Linux only (the obs-util
// tests/os_time.rs `#![cfg(unix)]` precedent).
#![cfg(target_os = "linux")]

mod common;

use common::pafake::{self, PaEvent};
use obs_audio_monitor_pulse::{
    AudioInput, PulseBackend, PulseMonitor, SourceState, set_monitoring_device,
};

/// The vectors' `mon_play <slot> <frames> <v0> <step>` input: planar float,
/// `L[i] = v0 + i*step`, `R[i] = -L[i]` (`utilrest_runner.c`).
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

fn f32le(x: f32) -> [u8; 4] {
    x.to_le_bytes()
}

/// create → (play) → destroy for one sink; returns the writes + the log lines.
/// Clears the observations first (the config + stats stay — several
/// independent sequences run inside one test).
fn play_sink(
    sink: (&str, &str, &str, u32, u8),
    dev: &str,
    play: Option<(f32, f32, u32)>,
) -> (Vec<Vec<u8>>, Vec<String>) {
    pafake::clear();
    pafake::set_server("pulse", "16.1", Some(sink.0));
    pafake::add_sink(sink.0, sink.1, sink.2, sink.3, sink.4);
    set_monitoring_device(Some(dev));
    let mut source = SourceState::new("src");
    let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");
    if let Some((v0, step, frames)) = play {
        let planes = tone(v0, step, frames);
        pafake::feed(&source, frames, &planes);
    }
    let writes = pafake::writes();
    PulseBackend::destroy(Some(&mut monitor));
    (writes, pafake::log_lines())
}

// ------------------------------------------------------- pulse_monitor_basic

#[test]
fn basic_buffers_until_tlength_then_writes() {
    let _guard = pafake::setup();
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "Speakers A", "f32", 48000, 2);
    set_monitoring_device(Some("default"));

    let mut source = SourceState::new("src");
    let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");
    assert_eq!(obs_audio_monitor_pulse::monitor_count(), 1);
    assert!(source.has_capture_callback());

    // 100 frames * 8 bytes = 800 < tlength (25 ms = 9600): buffered, corked,
    // nothing written.
    let planes = tone(0.25, 0.0, 100);
    pafake::feed(&source, 100, &planes);
    let events = pafake::events();
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, PaEvent::Write { .. } | PaEvent::Cork { .. })),
        "800 buffered bytes must not uncork or write: {events:?}"
    );

    // +1100 frames -> 9600 buffered: uncork + one 9600-byte write.
    let planes = tone(0.25, 0.0, 1100);
    pafake::feed(&source, 1100, &planes);
    let writes = pafake::writes();
    assert_eq!(
        writes.len(),
        1,
        "one write at tlength: {:?}",
        pafake::events()
    );
    // 1200 frames of L=0.25, R=-0.25 (the vector's first-24-bytes prefix).
    let pair: [u8; 8] = [
        f32le(0.25)[0],
        f32le(0.25)[1],
        f32le(0.25)[2],
        f32le(0.25)[3],
        f32le(-0.25)[0],
        f32le(-0.25)[1],
        f32le(-0.25)[2],
        f32le(-0.25)[3],
    ];
    assert_eq!(writes[0].len(), 9600);
    assert_eq!(
        writes[0],
        pair.iter().copied().cycle().take(9600).collect::<Vec<_>>()
    );
    assert!(
        pafake::events()
            .iter()
            .any(|e| matches!(e, PaEvent::Cork { corked: false })),
        "the stream uncorks at tlength"
    );

    // once running every packet is written immediately (10 frames = 80 bytes).
    let planes = tone(0.125, 0.0, 10);
    pafake::feed(&source, 10, &planes);
    let writes = pafake::writes();
    assert_eq!(writes.len(), 2);
    let pair2: Vec<u8> = f32le(0.125).into_iter().chain(f32le(-0.125)).collect();
    assert_eq!(
        writes[1],
        pair2.iter().copied().cycle().take(80).collect::<Vec<_>>()
    );

    // destroy: the stop sequence + the counters + the wrapper balance.
    PulseBackend::destroy(Some(&mut monitor));
    let events = pafake::events();
    let kinds: Vec<_> = events.iter().map(|e| format!("{e:?}")).collect();
    let text = kinds.join("|");
    assert!(text.contains("Disconnect"), "destroy disconnects: {text}");
    assert!(
        text.contains("WriteCallbackSet { set: false }"),
        "write callback cleared: {text}"
    );
    assert!(text.contains("StreamUnref"), "stream unrefed: {text}");
    assert_eq!(obs_audio_monitor_pulse::monitor_count(), 0);

    let logs = pafake::log_lines();
    assert!(logs.contains(&"info pulse-am: Server name: 'pulse 16.1'".to_string()));
    assert!(
        logs.contains(&"info pulse-am: Audio format: float32le, 48000 Hz, 2 channels".to_string())
    );
    assert!(logs.contains(&"info pulse-am: Started Monitoring in 'alsa_output.a'".to_string()));
    assert!(logs.contains(&"info pulse-am: Stopped Monitoring in 'alsa_output.a'".to_string()));
    assert!(logs.contains(&"info pulse-am: Got 3 packets with 1210 frames".to_string()));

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
        "the wrapper is balanced (D-2): {stats:?}"
    );
}

// ------------------------------------------------------- pulse_monitor_write

/// The write-vector setup (f32 48 kHz stereo, tlength 9600).
fn write_setup() -> SourceState {
    pafake::set_server("pulse", "16.1", Some("alsa_output.a"));
    pafake::add_sink("alsa_output.a", "A", "f32", 48000, 2);
    set_monitoring_device(Some("alsa_output.a"));
    SourceState::new("src")
}

#[test]
fn write_chunked_by_pa_offer() {
    let _guard = pafake::setup();
    let mut source = write_setup();
    pafake::set_begin_size(3200);
    let mut monitor = PulseBackend::create(&mut source).unwrap();
    let planes = tone(0.25, 0.0, 1200);
    pafake::feed(&source, 1200, &planes);
    // 9600 buffered / 3200 offered = three writes.
    let writes = pafake::writes();
    assert_eq!(writes.len(), 3);
    assert!(writes.iter().all(|w| w.len() == 3200));
    PulseBackend::destroy(Some(&mut monitor));
    assert!(
        pafake::log_lines().contains(&"info pulse-am: Got 1 packets with 1200 frames".to_string())
    );
}

#[test]
fn write_single_chunk_by_default() {
    let _guard = pafake::setup();
    let mut source = write_setup();
    let mut monitor = PulseBackend::create(&mut source).unwrap();
    let planes = tone(0.25, 0.0, 1200);
    pafake::feed(&source, 1200, &planes);
    let writes = pafake::writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].len(), 9600);
    PulseBackend::destroy(Some(&mut monitor));
}

#[test]
fn write_cancelled_when_pa_offers_more_than_buffered() {
    let _guard = pafake::setup();
    let mut source = write_setup();
    pafake::set_begin_size(100000);
    let mut monitor = PulseBackend::create(&mut source).unwrap();
    let planes = tone(0.25, 0.0, 1200);
    pafake::feed(&source, 1200, &planes);
    // 9600 buffered < the 65536-offer (clamped to the wbuf): cancel, nothing
    // written, the data stays queued.
    let events = pafake::events();
    assert!(
        events.iter().any(|e| matches!(e, PaEvent::CancelWrite)),
        "{events:?}"
    );
    assert!(
        !events.iter().any(|e| matches!(e, PaEvent::Write { .. })),
        "{events:?}"
    );
    PulseBackend::destroy(Some(&mut monitor));
}

#[test]
fn write_retries_after_failed_begin() {
    let _guard = pafake::setup();
    let mut source = write_setup();
    pafake::set_begin_ret(-1);
    let mut monitor = PulseBackend::create(&mut source).unwrap();
    let planes = tone(0.25, 0.0, 1200);
    pafake::feed(&source, 1200, &planes);
    // begin_write fails: nothing written, the data stays queued (the stream
    // did uncork at tlength first).
    let events = pafake::events();
    assert!(
        events.iter().any(|e| matches!(e, PaEvent::BeginWriteFail)),
        "{events:?}"
    );
    assert!(
        !events.iter().any(|e| matches!(e, PaEvent::Write { .. })),
        "{events:?}"
    );
    // the next packet succeeds and sends everything (2400 frames = 19200
    // bytes = exactly 2 x tlength, no growth).
    pafake::set_begin_ret(0);
    pafake::feed(&source, 1200, &planes);
    let writes = pafake::writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].len(), 19200);
    assert!(
        !pafake::events()
            .iter()
            .any(|e| matches!(e, PaEvent::SetBufferAttr { .. }))
    );
    PulseBackend::destroy(Some(&mut monitor));
    assert!(
        pafake::log_lines().contains(&"info pulse-am: Got 2 packets with 2400 frames".to_string())
    );
}

#[test]
fn write_grows_buffer_past_two_tlengths() {
    let _guard = pafake::setup();
    let mut source = write_setup();
    let mut monitor = PulseBackend::create(&mut source).unwrap();
    // 3000 frames = 24000 bytes > 2 x tlength (19200): the stream's tlength
    // is raised to the buffered size, then uncork + write.
    let planes = tone(0.25, 0.0, 3000);
    pafake::feed(&source, 3000, &planes);
    let events = pafake::events();
    let attr = events.iter().find_map(|e| match e {
        PaEvent::SetBufferAttr { tlength, .. } => Some(*tlength),
        _ => None,
    });
    assert_eq!(
        attr,
        Some(24000),
        "tlength raised to the buffered size: {events:?}"
    );
    let writes = pafake::writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].len(), 24000);
    PulseBackend::destroy(Some(&mut monitor));
}

#[test]
fn write_skipped_without_active_refs() {
    let _guard = pafake::setup();
    let mut source = write_setup();
    source.set_activate_refs(0);
    let mut monitor = PulseBackend::create(&mut source).unwrap();
    let planes = tone(0.25, 0.0, 1200);
    pafake::feed(&source, 1200, &planes);
    assert!(pafake::writes().is_empty(), "refs 0 skips the packet");
    PulseBackend::destroy(Some(&mut monitor));
    assert!(
        pafake::log_lines().contains(&"info pulse-am: Got 0 packets with 0 frames".to_string())
    );
}

// --------------------------------------- bug round 1: the skip paths still run the stream write
//
// C's `on_audio_playback` uses `goto unlock` for the skip paths, and the
// `unlock:` label falls through to `do_stream_write(param)` — the stream
// write runs on EVERY path after the try-lock succeeded (S-055 R39/R41,
// single exit). Queued data parked at/above tlength (a transient
// begin_write failure or a cancelled larger offer) therefore keeps its
// drain/uncork retry on skipped packets; with the source deactivated (refs
// 0) C plays the queued audio. The vectors do not cover the case (case 5
// of pulse_monitor_write.script skips with an empty pending) — these tests
// pin the oracle's fall-through.

/// Park the queue at tlength: a failed begin_write after the first packet
/// (the stream uncorks first — the buffered data reached tlength).
fn park_queue_at_tlength(source: &mut SourceState) -> Box<PulseMonitor> {
    pafake::set_begin_ret(-1);
    let monitor = PulseBackend::create(source).expect("create succeeds");
    let planes = tone(0.25, 0.0, 1200);
    pafake::feed(source, 1200, &planes);
    assert!(
        pafake::events()
            .iter()
            .any(|e| matches!(e, PaEvent::BeginWriteFail)),
        "the queued packet's write attempt failed: {:?}",
        pafake::events()
    );
    assert!(pafake::writes().is_empty());
    monitor
}

#[test]
fn write_skipped_refs_zero_still_writes_queued() {
    let _guard = pafake::setup();
    let mut source = write_setup();
    let mut monitor = park_queue_at_tlength(&mut source);
    let queued_count = pafake::events().len();

    // refs 0: the packet is skipped (not queued) — but the stream write
    // still runs (C's fall-through): the failed begin_write shows up as a
    // NEW event from the skipped feed (the early-return bug produced none).
    source.set_activate_refs(0);
    let second = tone(0.5, 0.0, 1200);
    pafake::feed(&source, 1200, &second);
    let events = pafake::events();
    assert_eq!(
        events.len(),
        queued_count + 1,
        "the skipped feed still ran the stream write: {events:?}"
    );
    assert!(matches!(events.last(), Some(PaEvent::BeginWriteFail)));
    assert!(pafake::writes().is_empty());

    // The next (still skipped) feed drains the queue: the written bytes are
    // the FIRST packet's — the skipped packets were never queued.
    pafake::set_begin_ret(0);
    pafake::feed(&source, 1200, &second);
    let writes = pafake::writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].len(), 9600);
    let pair: [u8; 8] = [
        f32le(0.25)[0],
        f32le(0.25)[1],
        f32le(0.25)[2],
        f32le(0.25)[3],
        f32le(-0.25)[0],
        f32le(-0.25)[1],
        f32le(-0.25)[2],
        f32le(-0.25)[3],
    ];
    assert_eq!(
        writes[0],
        pair.iter().copied().cycle().take(9600).collect::<Vec<_>>(),
        "the queued (first) packet drains — the skipped packets were not queued"
    );

    // only the first packet was accepted (the skips never queue).
    PulseBackend::destroy(Some(&mut monitor));
    assert!(
        pafake::log_lines().contains(&"info pulse-am: Got 1 packets with 1200 frames".to_string())
    );
}

#[test]
fn write_skipped_resample_fail_still_writes_queued() {
    let _guard = pafake::setup();
    let mut source = write_setup();
    let mut monitor = park_queue_at_tlength(&mut source);
    let queued_count = pafake::events().len();

    // The resampler fails (the C `audio_resampler_resample` returning
    // `false`): the packet is skipped (not queued) — the stream write still
    // runs (C's fall-through).
    pafake::set_resample_fail(true);
    let second = tone(0.5, 0.0, 1200);
    pafake::feed(&source, 1200, &second);
    let events = pafake::events();
    assert_eq!(
        events.len(),
        queued_count + 1,
        "the skipped feed still ran the stream write: {events:?}"
    );
    assert!(matches!(events.last(), Some(PaEvent::BeginWriteFail)));
    assert!(pafake::writes().is_empty());

    // A refs-0 feed (skipped again) drains the queue — the failed-resample
    // packet was never queued (the written bytes are the first packet's).
    pafake::set_resample_fail(false);
    pafake::set_begin_ret(0);
    source.set_activate_refs(0);
    pafake::feed(&source, 1200, &second);
    let writes = pafake::writes();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].len(), 9600);
    let pair: [u8; 8] = [
        f32le(0.25)[0],
        f32le(0.25)[1],
        f32le(0.25)[2],
        f32le(0.25)[3],
        f32le(-0.25)[0],
        f32le(-0.25)[1],
        f32le(-0.25)[2],
        f32le(-0.25)[3],
    ];
    assert_eq!(
        writes[0],
        pair.iter().copied().cycle().take(9600).collect::<Vec<_>>()
    );

    // only the first packet was accepted (the resample failure never queues).
    PulseBackend::destroy(Some(&mut monitor));
    assert!(
        pafake::log_lines().contains(&"info pulse-am: Got 1 packets with 1200 frames".to_string())
    );
}

#[test]
fn write_reentrant_feed_during_write_is_skipped() {
    // Bug round 1 (bug 2): the try-lock-busy return is the ONLY early exit
    // — a capture callback firing while `do_stream_write` holds the
    // playback lock (the engine firing on another thread; the fake fires it
    // synchronously from inside `pa_stream_begin_write`) returns without
    // queueing or writing (C: `pthread_mutex_trylock(...) != 0` → return,
    // S-055 R39). The nested feed's data never enters the queue: one write
    // of the outer packet, `Got 1 packets`.
    let _guard = pafake::setup();
    let mut source = write_setup();
    let mut monitor = PulseBackend::create(&mut source).expect("create succeeds");

    let source_ptr: *const SourceState = &source;
    let fired = std::rc::Rc::new(std::cell::Cell::new(false));
    let fired_in_hook = fired.clone();
    pafake::set_begin_write_hook(Some(Box::new(move || {
        if fired_in_hook.get() {
            return; // fire once (the outer write calls begin_write once)
        }
        fired_in_hook.set(true);
        let plane = vec![0u8; 16];
        let planes: [&[u8]; 1] = [&plane];
        // SAFETY: the hook runs synchronously inside the fake's
        // begin_write, on the test thread, while the outer `feed` holds an
        // immutable borrow of `source` — `feed` takes `&self` (a second
        // shared borrow: sound). The source outlives the hook (the hook is
        // cleared before the source dies).
        // ALIASING (intentional, test-only): `SourceState::feed` re-borrows
        // the monitor through its stored `NonNull` (`monitor.as_mut()`), so
        // the nested feed creates a second unique borrow of the monitor
        // while the outer feed's borrow is still live — overlapping unique
        // borrows, UB under Stacked/Tree Borrows (Miri would flag it), with
        // no product impact: the pattern deliberately models the engine
        // firing the capture callback on another thread (the exact scenario
        // bug 1's locking exists for) through a single-threaded fake, and
        // the nested call only try-locks and returns. If this crate ever
        // gains a Miri gate, route the nested fire through a busy-probe
        // seam instead of a full `feed` (at some fidelity cost) rather than
        // relying on this note.
        unsafe {
            (*source_ptr).feed(&AudioInput {
                frames: 4,
                planes: &planes,
            })
        };
    })));

    let planes = tone(0.25, 0.0, 1200);
    pafake::feed(&source, 1200, &planes);
    // The hook holds a pointer into the source — drop it before the source dies.
    pafake::set_begin_write_hook(None);

    assert!(fired.get(), "the hook fired inside begin_write");
    let writes = pafake::writes();
    assert_eq!(
        writes.len(),
        1,
        "the reentrant (busy) feed queued + wrote nothing: {writes:?}"
    );
    assert_eq!(writes[0].len(), 9600);
    PulseBackend::destroy(Some(&mut monitor));
    assert!(
        pafake::log_lines().contains(&"info pulse-am: Got 1 packets with 1200 frames".to_string()),
        "the busy feed never incremented the counters"
    );
}

// ----------------------------------------------------- pulse_monitor_formats

#[test]
fn formats_native_targets_exact_bytes() {
    let _guard = pafake::setup();
    // u8: tlength 4 (2 frames * 2 bytes at 100 Hz), write 8f709f60af50bf40.
    let (writes, logs) = play_sink(("u8", "", "u8", 100, 2), "u8", Some((0.125, 0.125, 4)));
    assert_eq!(
        writes,
        vec![vec![0x8f, 0x70, 0x9f, 0x60, 0xaf, 0x50, 0xbf, 0x40]]
    );
    assert!(logs.contains(&"info pulse-am: Audio format: u8, 100 Hz, 2 channels".to_string()));
    let ev = pafake::events();
    assert!(
        ev.iter().any(|e| matches!(
            e,
            PaEvent::StreamNew {
                format: 0,
                rate: 100,
                channels: 2,
                map_channels: 2,
                map0: 1,
                map3: 7,
                map4: 5,
                ..
            }
        )),
        "{ev:?}"
    );
    assert!(
        ev.iter()
            .any(|e| matches!(e, PaEvent::StreamConnect { tlength: 4, .. })),
        "{ev:?}"
    );

    // s16: tlength 8, write ff0f01f0ff1f01e0ff2f01d0ff3f01c0.
    let (writes, logs) = play_sink(("s16", "", "s16", 100, 2), "s16", Some((0.125, 0.125, 4)));
    assert_eq!(
        writes,
        vec![vec![
            0xff, 0x0f, 0x01, 0xf0, 0xff, 0x1f, 0x01, 0xe0, 0xff, 0x2f, 0x01, 0xd0, 0xff, 0x3f,
            0x01, 0xc0
        ]]
    );
    assert!(logs.contains(&"info pulse-am: Audio format: s16le, 100 Hz, 2 channels".to_string()));

    // s32: tlength 16, the vector's 24-byte prefix + the exact tail (frame 3
    // = 0.5 -> 2^30 / -2^30).
    let (writes, _logs) = play_sink(("s32", "", "s32", 100, 2), "s32", Some((0.125, 0.125, 4)));
    let mut expected = vec![
        0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0xf0, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00,
        0xe0, 0x00, 0x00, 0x00, 0x30, 0x00, 0x00, 0x00, 0xd0,
    ];
    expected.extend_from_slice(&0x40000000u32.to_le_bytes());
    expected.extend_from_slice(&0xc0000000u32.to_le_bytes());
    assert_eq!(writes, vec![expected]);

    // f32: tlength 16, the vector's 24-byte prefix + the exact tail (0.5 /
    // -0.5).
    let (writes, _logs) = play_sink(("f32", "", "f32", 100, 2), "f32", Some((0.125, 0.125, 4)));
    let mut expected = vec![
        0x00, 0x00, 0x00, 0x3e, 0x00, 0x00, 0x00, 0xbe, 0x00, 0x00, 0x80, 0x3e, 0x00, 0x00, 0x80,
        0xbe, 0x00, 0x00, 0xc0, 0x3e, 0x00, 0x00, 0xc0, 0xbe,
    ];
    expected.extend_from_slice(&f32le(0.5));
    expected.extend_from_slice(&f32le(-0.5));
    assert_eq!(writes, vec![expected]);
}

#[test]
fn formats_unsupported_fall_back_to_float32() {
    let _guard = pafake::setup();
    // s24 + a-law are not supported by OBS: float32 is requested + the log
    // says so (Q-6: the missing space after the comma is the vector text).
    let (writes, logs) = play_sink(("s24", "", "s24", 100, 2), "s24", Some((0.125, 0.125, 4)));
    assert!(logs.contains(&"info pulse-am: Audio format: s24le, 100 Hz, 2 channels".to_string()));
    assert!(logs.contains(&"info pulse-am: Sample format s24le not supported by OBS,using float32le instead for recording".to_string()));
    assert!(writes.len() == 1 && writes[0].len() == 32);
    let ev = pafake::events();
    assert!(
        ev.iter().any(|e| matches!(
            e,
            PaEvent::StreamNew {
                format: 5,
                rate: 100,
                channels: 2,
                ..
            }
        )),
        "float32 requested: {ev:?}"
    );

    let (writes, logs) = play_sink(
        ("alaw", "", "alaw", 100, 2),
        "alaw",
        Some((0.125, 0.125, 4)),
    );
    assert!(logs.contains(&"info pulse-am: Sample format aLaw not supported by OBS,using float32le instead for recording".to_string()));
    assert!(writes.len() == 1 && writes[0].len() == 32);
}

#[test]
fn formats_channel_counts_and_fallback() {
    let _guard = pafake::setup();
    // mono (1ch): map0 = MONO (0), tlength 4, write ff0fff1fff2fff3f.
    let (writes, _logs) = play_sink(("mono", "", "s16", 100, 1), "mono", Some((0.125, 0.125, 4)));
    assert_eq!(
        writes,
        vec![vec![0xff, 0x0f, 0xff, 0x1f, 0xff, 0x2f, 0xff, 0x3f]]
    );
    let ev = pafake::events();
    assert!(
        ev.iter().any(|e| matches!(
            e,
            PaEvent::StreamNew {
                format: 3,
                rate: 100,
                channels: 1,
                map_channels: 1,
                map0: 0,
                ..
            }
        )),
        "{ev:?}"
    );

    // ch3: tlength 12, the 24-byte write (L,R interleaved per channel).
    let (writes, _logs) = play_sink(("ch3", "", "s16", 100, 3), "ch3", Some((0.125, 0.125, 4)));
    assert_eq!(
        writes,
        vec![vec![
            0xff, 0x0f, 0x01, 0xf0, 0x01, 0xf0, 0xff, 0x1f, 0x01, 0xe0, 0x01, 0xe0, 0xff, 0x2f,
            0x01, 0xd0, 0x01, 0xd0, 0xff, 0x3f, 0x01, 0xc0, 0x01, 0xc0
        ]]
    );

    // ch7 is not an OBS layout: stereo is requested (D-4 — the port prints
    // the numbers, the C printed raw control characters).
    let (writes, logs) = play_sink(("ch7", "", "s16", 100, 7), "ch7", Some((0.125, 0.125, 4)));
    assert!(logs.contains(
        &"info pulse-am: 7 channels not supported by OBS,using 2 instead for recording".to_string()
    ));
    assert_eq!(
        writes,
        vec![vec![
            0xff, 0x0f, 0x01, 0xf0, 0xff, 0x1f, 0x01, 0xe0, 0xff, 0x2f, 0x01, 0xd0, 0xff, 0x3f,
            0x01, 0xc0
        ]]
    );
    let ev = pafake::events();
    assert!(
        ev.iter().any(|e| matches!(
            e,
            PaEvent::StreamNew {
                channels: 2,
                map_channels: 2,
                ..
            }
        )),
        "stereo requested: {ev:?}"
    );

    // ch4/ch5/ch6/ch8: native layouts; the vector does not play them (create +
    // destroy only -> "Got 0 packets with 0 frames"); the map fields differ.
    for (name, channels, tlength, map3, map4) in [
        ("ch4", 4u8, 16u32, 4, 5), // 4.0: map[3] = REAR_CENTER
        ("ch5", 5, 20, 7, 4),      // 4.1: map[4] = REAR_CENTER
        ("ch6", 6, 24, 7, 5),
        ("ch8", 8, 32, 7, 5),
    ] {
        let (writes, _logs) = play_sink((name, "", "s16", 100, channels), name, None);
        assert!(writes.is_empty(), "{name}: no play -> no writes");
        let ev = pafake::events();
        assert!(
            ev.iter().any(|e| matches!(e, PaEvent::StreamNew { channels: c, map_channels: mc, map3: m3, map4: m4, .. } if *c == channels && *mc == channels && *m3 == map3 && *m4 == map4)),
            "{name}: map fields wrong: {ev:?}"
        );
        assert!(
            ev.iter()
                .any(|e| matches!(e, PaEvent::StreamConnect { tlength: tl, .. } if *tl == tlength)),
            "{name}: tlength {tlength}"
        );
        assert!(
            pafake::log_lines().contains(&"info pulse-am: Got 0 packets with 0 frames".to_string())
        );
    }
}

// ------------------------------------------------------ pulse_monitor_volume

#[test]
fn volume_scaling_exact_bytes() {
    // mono sinks (1ch), vol 0.5: u8 878f979f, s16 ff07ff0fff17ff1f,
    // s32 00000008000000100000001800000020, f32 0000803d0000003e0000403e0000803e.
    let cases = vec![
        (("u8", "", "u8", 100, 1), vec![0x87, 0x8f, 0x97, 0x9f]),
        (
            ("s16", "", "s16", 100, 1),
            vec![0xff, 0x07, 0xff, 0x0f, 0xff, 0x17, 0xff, 0x1f],
        ),
        (
            ("s32", "", "s32", 100, 1),
            vec![
                0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x18, 0x00, 0x00,
                0x00, 0x20,
            ],
        ),
        (
            ("f32", "", "f32", 100, 1),
            vec![
                0x00, 0x00, 0x80, 0x3d, 0x00, 0x00, 0x00, 0x3e, 0x00, 0x00, 0x40, 0x3e, 0x00, 0x00,
                0x80, 0x3e,
            ],
        ),
    ];
    for (sink, expected) in cases {
        let _guard = pafake::setup();
        pafake::set_server("pulse", "16.1", Some(sink.0));
        pafake::add_sink(sink.0, sink.1, sink.2, sink.3, sink.4);
        set_monitoring_device(Some(sink.0));
        let mut source = SourceState::new("src");
        source.set_user_volume(0.5);
        let mut monitor = PulseBackend::create(&mut source).unwrap();
        let planes = tone(0.125, 0.125, 4);
        pafake::feed(&source, 4, &planes);
        assert_eq!(pafake::writes(), vec![expected], "{}", sink.0);
        PulseBackend::destroy(Some(&mut monitor));
    }
}

#[test]
fn volume_gate_skips_and_gain_wraps() {
    // vol 1.0000001 skips the scaling (close_float): the unscaled s16 bytes.
    {
        let _guard = pafake::setup();
        pafake::set_server("pulse", "16.1", Some("s16"));
        pafake::add_sink("s16", "", "s16", 100, 1);
        set_monitoring_device(Some("s16"));
        let mut source = SourceState::new("src");
        source.set_user_volume(1.0000001);
        let mut monitor = PulseBackend::create(&mut source).unwrap();
        let planes = tone(0.125, 0.125, 4);
        pafake::feed(&source, 4, &planes);
        assert_eq!(
            pafake::writes(),
            vec![vec![0xff, 0x0f, 0xff, 0x1f, 0xff, 0x2f, 0xff, 0x3f]]
        );
        PulseBackend::destroy(Some(&mut monitor));
    }
    // vol 0.0 silences u8 to the 128 midpoint: 80808080.
    {
        let _guard = pafake::setup();
        pafake::set_server("pulse", "16.1", Some("u8"));
        pafake::add_sink("u8", "", "u8", 100, 1);
        set_monitoring_device(Some("u8"));
        let mut source = SourceState::new("src");
        source.set_user_volume(0.0);
        let mut monitor = PulseBackend::create(&mut source).unwrap();
        let planes = tone(0.125, 0.125, 4);
        pafake::feed(&source, 4, &planes);
        assert_eq!(pafake::writes(), vec![vec![0x80, 0x80, 0x80, 0x80]]);
        PulseBackend::destroy(Some(&mut monitor));
    }
    // gain 2.0 on s16 wraps (no clipping): 8191*2 = 16382 = 0x3ffe -> fe3f,
    // then 0.3125/0.375/0.4375 -> fe4f/fe5f/fe6f (mon_play 0.25 + 0.0625).
    {
        let _guard = pafake::setup();
        pafake::set_server("pulse", "16.1", Some("s16"));
        pafake::add_sink("s16", "", "s16", 100, 1);
        set_monitoring_device(Some("s16"));
        let mut source = SourceState::new("src");
        source.set_user_volume(2.0);
        let mut monitor = PulseBackend::create(&mut source).unwrap();
        let planes = tone(0.25, 0.0625, 4);
        pafake::feed(&source, 4, &planes);
        assert_eq!(
            pafake::writes(),
            vec![vec![0xfe, 0x3f, 0xfe, 0x4f, 0xfe, 0x5f, 0xfe, 0x6f]]
        );
        PulseBackend::destroy(Some(&mut monitor));
    }
}
