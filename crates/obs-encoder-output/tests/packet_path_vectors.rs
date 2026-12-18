//! The S-041 encoutput packet-path replays (P2-22.3): the
//! `enc_packet_path` and `enc_hold_bframes` vectors of
//! `test/conformance/scripts/encoutput/` replayed through the real
//! [`obs_encoder_output`] packet path (the [`common`] harness is a port of
//! the C runner's in-scope command loop — `gen/encoutput_runner.c`) and
//! compared against the committed C-generated vectors
//! (`test/conformance/vectors/encoutput/*.expected`) — the packet-path +
//! `encstate` + `echo` lines **byte-for-byte**, in order.
//!
//! Scope (the P2-22.3 done-when — "traces equal the vectors"):
//!
//! - `enc_packet_path` (R08/R10): the `emit` injection path —
//!   `dts_usec = start_ts/1000 + dts_us - offset_usec` with the
//!   denominator-only `dts_us` (Q-1: the `tb=5/30` / `tb=7/30` B-frame
//!   packets), the `enc_start_ts` shift, the first-keyframe gate
//!   (the two withheld delta frames) and the SEI prefix on the first
//!   delivered packet (`sei=aabb` → size 3+2, `b0=aa`).
//! - `enc_hold_bframes` (R08/R11): the hold-back path — `vframe` through
//!   the `receive_video` model (R06: pause check, `start_ts` = the first
//!   accepted frame's timestamp, `frame.pts = cur_pts`, `cur_pts` advance)
//!   with the fake plugin's `hold=2 dts_delay=2 kf=0` — `received=false`
//!   delivers nothing and touches no state; the first received packet sets
//!   `offset_usec` from its negative `dts` (the C's truncate-toward-zero:
//!   `-66666`, not `-66667`); the `encstate` lines pin
//!   `first_received`/`start_ts`/`offset_usec`/`cur_pts`/`frames` (and the
//!   object-ish `init/active/callbacks/paired/outputs` the harness models).
//!
//! The vectors' remaining lines (creation logs, signals, plugin lifecycle,
//! the stop sequence) are the encoder/output object surface — P4-22/P4-23
//! (see the test matrix). `enc_flow_sync` — the third vector the subtask
//! lists — is **deferred to P4-22 with reason**: its trace runs through the
//! audio buffering/alignment (R07), the paired-encoder gating (R06(a)) and
//! the AV interleaver's start-up offsets (P2-24), none of which is in
//! P2-22's packet-path scope (its packet lines carry interleaver-applied
//! offsets — `interleave_packets`, obs-output.c:2222 — that the encoder
//! alone does not produce).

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
            other => panic!(
                "{name}.script line {lineno}: command {other} is outside the \
                 P2-22 packet-path replay scope (the audio pipeline / \
                 interleaver / output object belong to P4-22/P2-24 — see \
                 docs/tests/obs-encoder-output-packet_path_vectors.md)"
            ),
        }
    }
    h.output()
}

fn assert_replay_matches_vector(name: &str) {
    let actual_text = replay(name);
    let actual: Vec<&str> = actual_text.lines().collect();
    let expected = Harness::filter_vector(&expected_lines("encoutput", name));
    let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
    assert_eq!(
        actual, expected,
        "{name}: the replayed packet-path trace differs from the committed \
         C-generated vector"
    );
    // The filter must not be vacuous: each vector contributes packet-path
    // lines (a silently-empty comparison would pass anything).
    assert!(
        !expected.is_empty(),
        "{name}: the filtered vector is empty — the filter or the vector \
         changed"
    );
}

/// R08/R10 via the `emit` path (the done-when vector 1).
#[test]
fn vector_enc_packet_path() {
    assert_replay_matches_vector("enc_packet_path");
}

/// R08/R11 via the `vframe` hold-back path (the done-when vector 2).
#[test]
fn vector_enc_hold_bframes() {
    assert_replay_matches_vector("enc_hold_bframes");
}
