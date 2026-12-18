//! The S-041 encoutput delay replay (P2-23): the five `dl_*` vectors of
//! `test/conformance/scripts/encoutput/` (`dl_start`, `dl_stop_drop`,
//! `dl_force_stop`, `dl_reconnect_preserve`, `dl_reconnect_nopreserve`)
//! replayed through the real [`obs_encoder_output::delay`] buffer + the
//! output-side delay branches (the [`common::delay`] harness is a port
//! of the C runner's in-scope command loop — `gen/encoutput_runner.c` —
//! including the fake core's settle/gate thread model) and compared
//! against the committed C-generated vectors
//! (`test/conformance/vectors/encoutput/dl_*.expected`, generated from
//! the pinned C toolchain driving the real `obs-output.c` +
//! `obs-output-delay.c`) — the delay-observable lines **byte-for-byte**,
//! in order.
//!
//! Scope (the P2-23 done-whens):
//!
//! - P2-23.1 (the queue, R70–R73 + Q-8/Q-9): `dl_start` pins the
//!   release rule's boundaries (the START message is NOT released at
//!   exactly the delay — strictly greater — and releases one nanosecond
//!   later; the packets queued before the start release in order);
//!   `dl_stop_drop` pins the delayed stop (Q-9: `stop` only queues the
//!   STOP message + `stopping` — nothing happens until a later packet
//!   arrives, which releases the STOP with the stop request's
//!   timestamp; the packets behind it are dropped by the end thread's
//!   `cleanup_delay`); `dl_force_stop` pins the force path (R74: the
//!   queue is dropped, the plugin `stop` runs with ts=0, **Q-8: the
//!   `stop` signal fires twice** — the core's `end_data_capture` + the
//!   plugin's autoend `end_data_capture`) + Q-7 (the batch size
//!   accumulates across the restart: 5 → 10);
//! - P2-23.2 (PRESERVE, R72/R75): `dl_reconnect_preserve` pins the
//!   growing active delay during the outage (`delay_ns` = now −
//!   front.ts = 3999999999, `active_delay` 3) + the `delay_restart_refs`
//!   bookkeeping (1 during the outage, 0 after the successful restart's
//!   `actual_start`) + `reconnect_success`; `dl_reconnect_nopreserve`
//!   pins the unchanged delay (2000000000, `active_delay` 2) + the
//!   outage packets consumed-and-dropped (no delivery).
//!
//! The **interleaver** (P2-24) is behind the [`DelayHost::delay_callback`]
//! seam: `dl_start`/`dl_stop_drop` deliver packets (the release rule is
//! the delay buffer's — fully ported; what `interleave_packets` does
//! with them — the send gating, `total_frames`, the interleaved list —
//! is P2-24). The lines that depend on it are **excluded explicitly**
//! (the committed vector's lines, verbatim — `EXCLUDED` below, with the
//! reason); everything else compares byte-for-byte. The
//! `dl_force_stop`/`dl_reconnect_*` scripts never deliver, so they
//! replay in full. The unit tests (`src/delay.rs`) +
//! `tests/delay_behavior.rs` pin the mechanics value-wise (the measured
//! delay, Q-8/Q-9, PRESERVE growth) without the vector's object surface.

mod common;

use common::delay::DelayHarness;

/// Replay one script through the harness (the runner's main loop, in-scope
/// commands only — anything else aborts with the owning subtask; the
/// settle point runs after every line, like the C runner's `settle()`).
fn replay(name: &str) -> String {
    let mut h = DelayHarness::new();
    for (lineno, a) in DelayHarness::script(name) {
        match a[0].as_str() {
            "echo" => h.cmd_echo(&a),
            "video" => h.cmd_video(&a),
            "audio" => h.cmd_audio(&a),
            "clock" => h.cmd_clock(&a),
            "venc" => h.cmd_venc(&a, true),
            "aenc" => h.cmd_venc(&a, false),
            "out" => h.cmd_out(&a),
            "set_venc" => h.cmd_set_enc(&a, true),
            "set_aenc" => h.cmd_set_enc(&a, false),
            "set_delay" => h.cmd_set_delay(&a),
            "reconnect_cfg" => h.cmd_reconnect_cfg(&a),
            "poke_exp" => h.cmd_poke_exp(&a),
            "start" => h.cmd_start(&a),
            "stop" => h.cmd_stop(&a),
            "force_stop" => h.cmd_force_stop(&a),
            "signal_stop" => h.cmd_signal_stop(&a),
            "fire" => h.cmd_fire(),
            "emit" => h.cmd_emit(&a),
            "state" => h.cmd_state(&a),
            "queue" => h.cmd_queue(&a),
            "info" => h.cmd_info(&a),
            other => panic!(
                "{name}.script line {lineno}: command {other} is outside the \
                 P2-23 delay replay scope (the interleaver / output object / \
                 audio pipeline belong to P2-24/P4-22/P4-23 — see \
                 docs/tests/obs-encoder-output-delay_vectors.md)"
            ),
        }
        h.settle();
    }
    h.output()
}

/// The done-when compare: the replay equals the committed vector minus
/// the explicitly excluded lines (the interleaver-dependent content —
/// P2-24), byte-for-byte and in order. The exclusions are the vector's
/// own lines (verbatim — the compare catches any accidental divergence
/// in everything else).
fn compare(name: &str, excluded: &[&str]) {
    let actual = replay(name);
    let actual: Vec<&str> = actual.lines().collect();
    let full = DelayHarness::expected(name);
    let expected: Vec<&str> = full
        .iter()
        .map(String::as_str)
        .filter(|l| !excluded.contains(l))
        .collect();
    assert_eq!(
        actual, expected,
        "{name}: the replayed delay trace differs from the committed \
         C-generated vector"
    );
    // The filter must not be vacuous.
    assert!(
        !expected.is_empty(),
        "{name}: the filtered vector is empty — the filter or the vector changed"
    );
    // Every exclusion must actually appear in the vector (a stale
    // exclusion list is caught here).
    for ex in excluded {
        assert!(
            full.iter().any(|l| l == ex),
            "{name}: the excluded line is not in the committed vector: {ex}"
        );
    }
}

/// P2-23.1 — `dl_start`: the release-rule boundaries (strictly greater;
/// the START message releases one nanosecond past the delay), the queued
/// packets releasing in order, R70's getters. Excluded: the
/// interleaver-dependent lines (the V0 delivery + the two post-delivery
/// `state` lines + the `queue` line — P2-24).
#[test]
fn vector_dl_start() {
    compare(
        "dl_start",
        &[
            // The interleaver's send of the first video packet
            // (interleave_packets → send_interleaved — P2-24).
            "plugin out o pkt V0 pts=0 dts=0 usec=0 kf=1 size=4 tb=1/30 b0=02",
            // The post-delivery state lines (queued/recv/hi fields —
            // P2-24's interleaver state; the delay fields they carry are
            // pinned by the pre-delivery state lines + the info line).
            "state o active=1 data_active=1 delay_active=1 delay_capturing=1 reconnecting=0 stopping=0 stop_code=0 total_frames=1 delay_ns=2000000000 refs=0 queued=1 recv_v=10 recv_a=1 hi_a=0 hi_v0=0 voff=0 aoff=0 batch=5 retries=0 cur_ms=0",
            "state o active=1 data_active=1 delay_active=1 delay_capturing=1 reconnecting=0 stopping=0 stop_code=0 total_frames=1 delay_ns=2000000000 refs=0 queued=3 recv_v=10 recv_a=1 hi_a=42666 hi_v0=0 voff=0 aoff=0 batch=5 retries=0 cur_ms=0",
            // The interleaved list (P2-24).
            "queue o n=3 delayq=1: A0@0 A0@21333 A0@42666",
        ],
    );
}

/// P2-23.1 — `dl_stop_drop`: the delayed stop (Q-9: nothing happens at
/// `stop` until a later packet arrives; the STOP releases with the stop
/// request's timestamp 3500000000; the packets behind it are dropped by
/// the end thread's cleanup — R73). Excluded: the V0 delivery + the
/// delivery-dependent `Total frames output` line + the two final state
/// lines (P2-24's interleaver state).
#[test]
fn vector_dl_stop_drop() {
    compare(
        "dl_stop_drop",
        &[
            "plugin out o pkt V0 pts=0 dts=0 usec=0 kf=1 size=4 tb=1/30 b0=02",
            // total_frames is the interleaver's counter (send_interleaved
            // — P2-24); the drawn-frames line (0) compares.
            "log info Output 'o': Total frames output: 1",
            // The final state lines (queued/recv/hi/total_frames —
            // P2-24's interleaver state; delay_active/delay_ns/refs = 0
            // are pinned by the info line + the unit tests).
            "state o active=0 data_active=0 delay_active=0 delay_capturing=0 reconnecting=0 stopping=0 stop_code=0 total_frames=1 delay_ns=0 refs=0 queued=3 recv_v=10 recv_a=1 hi_a=42666 hi_v0=0 voff=0 aoff=0 batch=5 retries=0 cur_ms=0",
        ],
    );
}

/// P2-23.1 — `dl_force_stop`: the force path in full (R74: the queue
/// dropped — delayq 2 → 0; the plugin `stop` with ts=0; **Q-8: the
/// `stop` signal twice**; the restart with the accumulated batch size —
/// Q-7: 5 → 10). Byte-for-byte, no exclusions.
#[test]
fn vector_dl_force_stop() {
    compare("dl_force_stop", &[]);
}

/// P2-23.2 — `dl_reconnect_preserve`: the PRESERVE path (R72/R75: the
/// front entry not released while reconnecting, `active_delay_ns = now −
/// front.ts` — 3999999999, `active_delay` 3; `delay_restart_refs` 1 → 0
/// across the restart; `reconnect_success`; the buffer intact).
/// Byte-for-byte, no exclusions (the script never delivers).
#[test]
fn vector_dl_reconnect_preserve() {
    compare("dl_reconnect_preserve", &[]);
}

/// P2-23.2 — `dl_reconnect_nopreserve`: without PRESERVE the active
/// delay stays at the configured value (2000000000, `active_delay` 2)
/// and the outage packets are consumed-and-dropped (R75 — no delivery).
/// Byte-for-byte, no exclusions.
#[test]
fn vector_dl_reconnect_nopreserve() {
    compare("dl_reconnect_nopreserve", &[]);
}
