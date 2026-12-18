//! The S-041 encoutput pause/resume replay (P2-22.2): the
//! `enc_pause_resume` vector of `test/conformance/scripts/encoutput/`
//! replayed through the real [`obs_encoder_output`] pause + timestamp
//! logic (the [`common`] harness is a port of the C runner's in-scope
//! command loop — `gen/encoutput_runner.c`, including the
//! `pause`/`pausestate`/`pausecheck`/`pausereset`/`emit_ts` commands and
//! the fake core's `video_frame_interval_ns` fix) and compared against the
//! committed C-generated vector
//! (`test/conformance/vectors/encoutput/enc_pause_resume.expected`) — the
//! pause/packet lines **byte-for-byte**, in order.
//!
//! Scope (the P2-22.2 done-when — "pause/resume trace equal"):
//!
//! - the pause-state transitions (obs-output.c, ported by reading the C —
//!   pause/unpause is explicitly NOT specified, S-041 §1.2/§11):
//!   `ts_start` = `get_closest_v_ts` (the frame boundary closest to the
//!   request, anchored on `last_video_ts`), `end_pause` at the unpause
//!   (`ts_end`, `ts_offset += ts_end - ts_start`), the `pause_can_start`/
//!   `pause_can_stop` guards and the `obs_output_pause` already-in-state
//!   short-circuit;
//! - `video_pause_check`'s four branches (R06(b)): not paused → deliver;
//!   `ts < ts_start` → deliver; `ts >= ts_start` (and `!= ts_end`) → hold;
//!   `ts == ts_end` → deliver + clear;
//! - the R08 timestamp pair across the pause: `dts_usec` unchanged,
//!   `sys_dts_usec = dts_usec + ts_offset/1000` — and `ts_offset`
//!   accumulating at the UNPAUSE (a mid-pause packet has `sys == dts`);
//! - `pause_reset` clearing all four fields (R05's first-callback side
//!   effect — the harness runs it at `start`, and the script re-runs it
//!   explicitly via `pausereset`);
//! - a second pause/unpause cycle accumulating `ts_offset` further.
//!
//! `encoder->paused` (the output-side flag) is fake input here — P4-23
//! owns the real wiring (the subtask's note). The vector's remaining lines
//! (creation logs, signals, the stop sequence) are the output object
//! surface — P4-23 (see the test matrix).

mod common;

use common::{Harness, expected_lines, script_lines};

/// Replay one script through the harness (the runner's main loop, in-scope
/// commands only — anything else aborts with the owning subtask).
fn replay(name: &str) -> String {
    let mut h = Harness::new();
    for (lineno, a) in script_lines("encoutput", name) {
        match a[0].as_str() {
            "video" => h.cmd_video(&a),
            "audio" => h.cmd_audio(&a),
            "clock" => h.cmd_clock(&a),
            "echo" => h.cmd_echo(&a),
            "venc" => h.cmd_venc(&a, true),
            "aenc" => h.cmd_venc(&a, false),
            "out" => h.cmd_out(&a),
            "set_venc" => h.cmd_set_enc(&a, true),
            "set_aenc" => h.cmd_set_enc(&a, false),
            "start" => h.cmd_start(&a),
            "stop" => h.cmd_stop(&a),
            "enc_start_ts" => h.cmd_enc_start_ts(&a),
            "encstate" => h.cmd_encstate(&a),
            "emit" => h.cmd_emit(&a),
            "emit_ts" => h.cmd_emit_ts(&a),
            "vframe" => h.cmd_vframe(&a),
            "pause" => h.cmd_pause(&a),
            "pausestate" => h.cmd_pausestate(&a),
            "pausecheck" => h.cmd_pausecheck(&a),
            "pausereset" => h.cmd_pausereset(&a),
            other => panic!(
                "{name}.script line {lineno}: command {other} is outside the \
                 P2-22 pause/packet-path replay scope (the audio pipeline / \
                 interleaver / output object belong to P4-22/P2-24 — see \
                 docs/tests/obs-encoder-output-pause_vectors.md)"
            ),
        }
    }
    h.output()
}

/// The done-when: the pause/resume trace equals the committed vector.
#[test]
fn vector_enc_pause_resume() {
    let actual_text = replay("enc_pause_resume");
    let actual: Vec<&str> = actual_text.lines().collect();
    let expected = Harness::filter_vector(&expected_lines("encoutput", "enc_pause_resume"));
    let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
    assert_eq!(
        actual, expected,
        "enc_pause_resume: the replayed pause/resume trace differs from the \
         committed C-generated vector"
    );
    // The filter must not be vacuous.
    assert!(
        !expected.is_empty(),
        "enc_pause_resume: the filtered vector is empty — the filter or the \
         vector changed"
    );
    // And the trace must actually exercise the pause branches (the
    // hold/deliver/reset outcomes all appear — value-independent guards
    // against a vacuous pass; the byte-exact compare above is the check).
    assert!(
        expected.iter().any(|l| l.ends_with("-> 1")),
        "no held frame (-> 1) in the trace"
    );
    assert!(
        expected.iter().any(|l| l.ends_with("-> 0")),
        "no delivered frame (-> 0) in the trace"
    );
    assert!(
        expected.iter().any(|l| l.starts_with("pausereset ")),
        "no pause_reset in the trace"
    );
    assert!(
        expected
            .iter()
            .any(|l| l.contains("ts_offset=") && !l.ends_with("ts_offset=0")),
        "no accumulated ts_offset in the trace"
    );
}
