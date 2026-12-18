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
//! `obs-output-delay.c`) — **every** line, byte-for-byte, in order.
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
//! The **interleaver** (P2-24, [`obs_encoder_output::interleave`]) is
//! wired behind the [`DelayHost::delay_callback`] seam: the released
//! packets route to the real interleaver, so the delivery lines
//! (`plugin out … pkt`), the `total_frames` counter, the `state`
//! line's interleaver fields (`queued`/`recv_*`/`hi_*`/`voff`/`aoff`/
//! `batch`) and the `queue` line's interleaved list are all real —
//! `dl_start`/`dl_stop_drop` replay **in full** now (the P2-23
//! exclusions are gone: the V0 delivery, the post-delivery `state`
//! lines, the `queue` line and the `Total frames output` line all
//! compare byte-for-byte against the C oracle's output). The
//! `dl_force_stop`/`dl_reconnect_*` scripts never deliver (the
//! interleaver stays untouched — the `state`/`queue` lines carry the
//! reset state, R40). The unit tests (`src/delay.rs`) +
//! `tests/delay_behavior.rs` pin the delay mechanics value-wise (the
//! measured delay, Q-8/Q-9, PRESERVE growth); the interleaver's own
//! vectors (`il_*`) replay in `tests/interleave_vectors.rs`.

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
                 delay replay scope (the output object / audio pipeline belong \
                 to P4-22/P4-23 — see \
                 docs/tests/obs-encoder-output-delay_vectors.md)"
            ),
        }
        h.settle();
    }
    h.output()
}

/// The done-when compare: the replay equals the committed C-generated
/// vector **in full** — every line, byte-for-byte and in order (the
/// interleaver is real now: P2-24's `interleave` module sits behind the
/// `delay_callback` seam, so the delivery/state/queue/Total-frames lines
/// compare too).
fn compare(name: &str) {
    let actual = replay(name);
    let actual: Vec<&str> = actual.lines().collect();
    let full = DelayHarness::expected(name);
    let expected: Vec<&str> = full.iter().map(String::as_str).collect();
    assert_eq!(
        actual, expected,
        "{name}: the replayed delay trace differs from the committed \
         C-generated vector"
    );
    assert!(
        !expected.is_empty(),
        "{name}: the vector is empty — the replay or the vector changed"
    );
}

/// P2-23.1 — `dl_start`: the release-rule boundaries (strictly greater;
/// the START message releases one nanosecond past the delay), the queued
/// packets releasing in order, R70's getters — **in full**, including the
/// interleaver's lines (the V0 delivery at the equal-`dts_usec` tie-break,
/// the post-delivery `state` lines + the interleaved `queue` list —
/// P2-24's interleaver, now real).
#[test]
fn vector_dl_start() {
    compare("dl_start");
}

/// P2-23.1 — `dl_stop_drop`: the delayed stop (Q-9: nothing happens at
/// `stop` until a later packet arrives; the STOP releases with the stop
/// request's timestamp 3500000000; the packets behind it are dropped by
/// the end thread's cleanup — R73) — **in full**, including the V0
/// delivery + the `Total frames output: 1` line + the final state lines
/// (P2-24's interleaver state, now real).
#[test]
fn vector_dl_stop_drop() {
    compare("dl_stop_drop");
}

/// P2-23.1 — `dl_force_stop`: the force path in full (R74: the queue
/// dropped — delayq 2 → 0; the plugin `stop` with ts=0; **Q-8: the
/// `stop` signal twice**; the restart with the accumulated batch size —
/// Q-7: 5 → 10). Byte-for-byte, no exclusions.
#[test]
fn vector_dl_force_stop() {
    compare("dl_force_stop");
}

/// P2-23.2 — `dl_reconnect_preserve`: the PRESERVE path (R72/R75: the
/// front entry not released while reconnecting, `active_delay_ns = now −
/// front.ts` — 3999999999, `active_delay` 3; `delay_restart_refs` 1 → 0
/// across the restart; `reconnect_success`; the buffer intact).
/// Byte-for-byte, no exclusions (the script never delivers — the
/// interleaver stays at the reset state, R40).
#[test]
fn vector_dl_reconnect_preserve() {
    compare("dl_reconnect_preserve");
}

/// P2-23.2 — `dl_reconnect_nopreserve`: without PRESERVE the active
/// delay stays at the configured value (2000000000, `active_delay` 2)
/// and the outage packets are consumed-and-dropped (R75 — no delivery).
/// Byte-for-byte, no exclusions.
#[test]
fn vector_dl_reconnect_nopreserve() {
    compare("dl_reconnect_nopreserve");
}
