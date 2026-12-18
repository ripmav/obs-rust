//! The S-041 encoutput interleaver replay (P2-24): the eleven `il_*`
//! vectors of `test/conformance/scripts/encoutput/` replayed through the
//! real [`obs_encoder_output::interleave`] interleaver (the
//! [`common::delay`] harness is a port of the C runner's in-scope command
//! loop — `gen/encoutput_runner.c` — and routes every emitted packet to
//! the production [`Interleaver`] behind the host seam) and compared
//! against the committed C-generated vectors
//! (`test/conformance/vectors/encoutput/il_*.expected`, generated from the
//! pinned C toolchain driving the real `obs-output.c`) — **every** line,
//! byte-for-byte, in order.
//!
//! The vectors pin the subtasks' done-whens (spec S-041 §5.4 R40–R50):
//!
//! - **P2-24.1 interleave/send** (R41–R43, R46–R49): `il_start_basic`
//!   (the start-up: buffer until both streams delivered a first packet and
//!   audio extends past the first video, then release one at a time),
//!   `il_offsets` (R47: video offset = first PTS, audio offset = first DTS
//!   only if > 0; B-frame-style video gets a negative dts),
//!   `il_steady_state` (R48: a packet releases only when the opposing
//!   stream has a higher dts_usec; one per arrival; the queue is sorted by
//!   dts_usec with video before audio at equal dts_usec — R43),
//!   `il_multitrack_audio` / `il_multitrack_video` (start-up needs a first
//!   packet from EVERY track; the track index rides the packet),
//!   `il_gating_keyframe` (R41's two gate layers: the encoder layer's
//!   first-keyframe hold + the interleaver layer's drop-before-insert with
//!   the discard of queued audio older than the dropped packet),
//!   `il_audio_priming` (R46/R47: the AAC/Opus priming packets with dts
//!   <= 0 are kept and do not change the audio offset);
//! - **P2-24.2 congestion** (R45, R50): `il_prune_far_audio` /
//!   `il_prune_two_audio_tracks` (R45's start-up prune — **Q-5: the
//!   decision uses the LAST audio track's gap, not the largest**; Q-4b:
//!   the prune discards `[0, max_idx]` inclusive), `il_batch_accumulates`
//!   (**Q-7: `interleaver_max_batch_size` is `+=`-accumulated and never
//!   reset** — 5, 10, 15 across three starts of the same output),
//!   `il_batch_overflow` (R48: at most two packets per arrival — the
//!   second only when `count - 1 > interleaver_max_batch_size`);
//! - **P2-24.3 golden traces**: these eleven replays **are** the golden
//!   traces (the interleaver queue traces committed as `il_*.expected`).
//!
//! The unit tests (`src/interleave.rs`) pin the same mechanics value-wise
//! (the batch accumulation, the R43 tie-breaks, Q-2's recompute, Q-5/Q-4b's
//! prune, R46's priming, R48's two-per-arrival, R49's ept logs, R41's
//! gate, R45's failure paths, R47's audio-past-video) without the vector's
//! object surface.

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
            "start" => h.cmd_start(&a),
            "stop" => h.cmd_stop(&a),
            "emit" => h.cmd_emit(&a),
            "state" => h.cmd_state(&a),
            "queue" => h.cmd_queue(&a),
            "encstate" => h.cmd_encstate(&a),
            "enc_start_ts" => h.cmd_enc_start_ts(&a),
            other => panic!(
                "{name}.script line {lineno}: command {other} is outside the \
                 P2-24 interleaver replay scope (the output object / audio \
                 pipeline belong to P4-22/P4-23 — see \
                 docs/tests/obs-encoder-output-interleave_vectors.md)"
            ),
        }
        h.settle();
    }
    h.output()
}

/// The done-when compare: the replay equals the committed C-generated
/// vector **in full** — every line, byte-for-byte and in order (the
/// interleaver is the production [`obs_encoder_output::interleave`]
/// module, so the delivery/state/queue/encstate lines all compare).
fn compare(name: &str) {
    let actual = replay(name);
    let actual: Vec<&str> = actual.lines().collect();
    let full = DelayHarness::expected(name);
    let expected: Vec<&str> = full.iter().map(String::as_str).collect();
    assert_eq!(
        actual, expected,
        "{name}: the replayed interleaver trace differs from the committed \
         C-generated vector"
    );
    assert!(
        !expected.is_empty(),
        "{name}: the vector is empty — the replay or the vector changed"
    );
}

/// P2-24.1 — `il_start_basic`: the start-up (buffer until both streams
/// delivered a first packet and audio extends past the first video, then
/// release one at a time; the queue sorted by dts_usec).
#[test]
fn vector_il_start_basic() {
    compare("il_start_basic");
}

/// P2-24.1 — `il_offsets`: R47's offsets (video offset = first PTS, audio
/// offset = first DTS only if > 0; B-frame-style video dts < pts → negative
/// dts; Q-2: dts_usec recomputed from dts alone).
#[test]
fn vector_il_offsets() {
    compare("il_offsets");
}

/// P2-24.1 — `il_steady_state`: R48 (a packet releases only when the
/// opposing stream has a higher dts_usec; one per arrival) + R43 (the queue
/// sorted by dts_usec, video before audio at equal dts_usec).
#[test]
fn vector_il_steady_state() {
    compare("il_steady_state");
}

/// P2-24.1 — `il_multitrack_audio`: two audio tracks (start-up needs a
/// first packet from EVERY track; audio must extend past the first video on
/// every track; the track index rides the packet; ties keep arrival order).
#[test]
fn vector_il_multitrack_audio() {
    compare("il_multitrack_audio");
}

/// P2-24.1 — `il_multitrack_video`: two video tracks (start-up needs a
/// keyframe on every video track; video packets with equal dts_usec are
/// ordered by track index — R43; the received flags are per track).
#[test]
fn vector_il_multitrack_video() {
    compare("il_multitrack_video");
}

/// P2-24.1 — `il_gating_keyframe`: R41's two gate layers (the encoder
/// layer's first-keyframe hold + the interleaver layer's drop-before-insert
/// with the discard of queued audio older than the dropped packet).
#[test]
fn vector_il_gating_keyframe() {
    compare("il_gating_keyframe");
}

/// P2-24.1 — `il_audio_priming`: R46/R47 (the AAC/Opus priming packets with
/// dts <= 0 are kept and do not change the audio offset — the offset is only
/// updated when the first audio dts is positive).
#[test]
fn vector_il_audio_priming() {
    compare("il_audio_priming");
}

/// P2-24.2 — `il_prune_far_audio`: R45's start-up prune (when the first
/// audio packet is more than one video frame duration after the first video
/// packet, the early video packets are discarded until video and audio are
/// within one frame).
#[test]
fn vector_il_prune_far_audio() {
    compare("il_prune_far_audio");
}

/// P2-24.2 — `il_prune_two_audio_tracks`: R45 with several audio tracks
/// (**Q-5: the decision uses the LAST audio track's gap, not the largest**;
/// Q-4b: the prune discards `[0, max_idx]` inclusive of the offending audio).
#[test]
fn vector_il_prune_two_audio_tracks() {
    compare("il_prune_two_audio_tracks");
}

/// P2-24.2 — `il_batch_accumulates`: **Q-7** (`interleaver_max_batch_size`
/// is `+=`-accumulated and never reset — 5, 10, 15 across three starts of
/// the same output).
#[test]
fn vector_il_batch_accumulates() {
    compare("il_batch_accumulates");
}

/// P2-24.2 — `il_batch_overflow`: R48 (a burst releases more than one
/// packet per arrival: after sending one, if more than
/// `interleaver_max_batch_size` packets are still eligible, one additional
/// packet is sent).
#[test]
fn vector_il_batch_overflow() {
    compare("il_batch_overflow");
}
