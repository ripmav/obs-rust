//! The audiomix conformance replay (P2-13): the in-scope vectors of
//! `test/conformance/scripts/audiomix/` replayed through the real
//! `obs_audio_mix` code (the [`common`] harness is a port of the C runner's
//! script loop) and compared **byte-for-byte** against the committed
//! C-generated vectors (`test/conformance/vectors/audiomix/*.expected`).
//!
//! Scope (the P2-13 done-whens):
//!
//! - P2-13.1 (source buffers / render order): `10_basic_mix`,
//!   `13_two_sources`, `14_render_order`, `19_double_root`.
//! - P2-13.2 (alignment): `12_start_offset`, `18_ignore_audio_no_ts`,
//!   `21_buffering_fixed`, `22_buffering_maxed`, `23_discard_stopped`,
//!   `24_tasks` (the timestamp cases equal C).
//! - P2-13.3 (mute/monitoring): `37_monitoring` (Q-1) and `19_double_root`
//!   (Q-2) — the golden.
//! - P2-13.4 (missing data): `20_buffering_dynamic` (Q-8, the gap test).
//! - P2-13.5 (golden): `60_golden_8x6_10s` — 8 sources × 6 mixes × 10 s
//!   PCM, per-tick FNV-1a-64 hash-compare against the C build (see
//!   `golden_8x6_10s` below).
//!
//! The remaining audiomix scripts are **deferred** (each with the owning
//! subtask — see `docs/tests/obs-audio-mix-mixer.md`): the ingestion /
//! resampler / balance / filter / PTT scripts (30–36, 38, 39 — P4-05 /
//! P2-16 / P2-06.2), the volume-and-render-command scripts (11, 15, 17 —
//! the P2-16 kernels; the action machinery they need *is* ported for Q-1)
//! and the fader/volmeter scripts (40–56 — P2-14).
//!
//! Log lines: the spec's tolerance compares log *levels* only; this harness
//! compares the full `log <level> <message>` text (the port reproduces the
//! C format strings exactly — the stricter check subsumes the tolerance).

mod common;

use std::path::PathBuf;

use common::{Harness, tokenize};

fn conformance_path(parts: &[&str]) -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.push("../../test/conformance");
    for part in parts {
        p.push(part);
    }
    p
}

/// Replay one script through the harness (the runner's main loop).
fn replay(name: &str) -> String {
    let script_path = conformance_path(&["scripts", "audiomix", &format!("{name}.script")]);
    let text = std::fs::read_to_string(&script_path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", script_path.display()));
    let mut h = Harness::new();
    for (lineno, line) in text.lines().enumerate() {
        let a = tokenize(line);
        if a.is_empty() {
            continue;
        }
        match a[0].as_str() {
            "init" => h.cmd_init(&a),
            "clock" => h.cmd_clock(&a),
            "source" => h.cmd_source(&a),
            "custom" => h.cmd_custom(&a),
            "child" => h.cmd_child(&a),
            "set" => h.cmd_set(&a),
            "dup_source" => h.cmd_dup_source(&a),
            "video_mix" => h.cmd_video_mix(&a),
            "channel" => h.cmd_channel(&a),
            "output" => h.cmd_output(&a),
            "timeline" => h.cmd_timeline(&a),
            "run" => h.cmd_run(&a),
            "tick" => h.cmd_tick(&a),
            "dump_mix" => h.cmd_dump_mix(&a),
            "state" => h.cmd_state(&a),
            "mixer_info" => h.cmd_mixer_info(&a),
            "render" => h.cmd_render(&a),
            "task" => h.cmd_task(&a),
            "hash_mixes" => h.cmd_hash_mixes(),
            other => panic!("{name}.script line {}: unknown command {other}", lineno + 1),
        }
    }
    h.output()
}

/// Compare one vector against its committed `.expected` (byte-for-byte; on
/// mismatch report the first differing line with context).
fn compare(name: &str) {
    let expected_path = conformance_path(&["vectors", "audiomix", &format!("{name}.expected")]);
    let expected = std::fs::read_to_string(&expected_path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", expected_path.display()));
    let got = replay(name);
    if got == expected {
        return;
    }
    let exp_lines: Vec<&str> = expected.lines().collect();
    let got_lines: Vec<&str> = got.lines().collect();
    let mut msg = format!("vector {name}: output differs from the C reference\n");
    let n = exp_lines.len().max(got_lines.len());
    let mut shown = 0;
    for i in 0..n {
        let e = exp_lines.get(i).copied().unwrap_or("<eof>");
        let g = got_lines.get(i).copied().unwrap_or("<eof>");
        if e != g {
            let from = i.saturating_sub(2);
            for j in from..n.min(i + 3) {
                msg.push_str(&format!(
                    "  line {}: expected {:?} got {:?}\n",
                    j + 1,
                    exp_lines.get(j).copied().unwrap_or("<eof>"),
                    got_lines.get(j).copied().unwrap_or("<eof>")
                ));
            }
            shown += 1;
            if shown >= 3 {
                break;
            }
        }
    }
    panic!("{msg}");
}

macro_rules! vector_test {
    ($func:ident, $script:literal) => {
        #[test]
        fn $func() {
            compare($script);
        }
    };
}

vector_test!(vector_10_basic_mix, "10_basic_mix");
vector_test!(vector_12_start_offset, "12_start_offset");
vector_test!(vector_13_two_sources, "13_two_sources");
vector_test!(vector_14_render_order, "14_render_order");
vector_test!(vector_18_ignore_audio_no_ts, "18_ignore_audio_no_ts");
vector_test!(vector_19_double_root, "19_double_root");
vector_test!(vector_20_buffering_dynamic, "20_buffering_dynamic");
vector_test!(vector_21_buffering_fixed, "21_buffering_fixed");
vector_test!(vector_22_buffering_maxed, "22_buffering_maxed");
vector_test!(vector_23_discard_stopped, "23_discard_stopped");
vector_test!(vector_24_tasks, "24_tasks");
vector_test!(vector_37_monitoring, "37_monitoring");
vector_test!(vector_60_golden_8x6_10s, "60_golden_8x6_10s");

/// Harness smoke: the runner's `set` parses both a double and an int per
/// call (C prefix semantics — `strtoll("0.5") == 0`), so a float property
/// value must not panic the int parse. The in-scope vectors never set one;
/// the deferred 11/15/17 would (`set a volume 0.5`).
#[test]
fn harness_set_float_property() {
    let mut h = Harness::new();
    h.cmd_init(&["init".to_owned(), "48000".to_owned(), "2".to_owned()]);
    h.cmd_source(&["source".to_owned(), "a".to_owned(), "input".to_owned()]);
    h.cmd_set(&[
        "set".to_owned(),
        "a".to_owned(),
        "volume".to_owned(),
        "0.5".to_owned(),
    ]);
    h.cmd_set(&[
        "set".to_owned(),
        "a".to_owned(),
        "mute".to_owned(),
        "1".to_owned(),
    ]);
    h.cmd_set(&[
        "set".to_owned(),
        "a".to_owned(),
        "sync_offset".to_owned(),
        "-1".to_owned(),
    ]);
    h.cmd_render(&["render".to_owned(), "a".to_owned(), "3".to_owned()]);
    let out = h.output();
    assert!(out.contains("render a pending=1 ts=0"), "{out}");
    assert!(h.mixer.source(0).user_muted);
    assert_eq!(h.mixer.source(0).user_volume, 0.5);
    assert_eq!(h.mixer.source(0).sync_offset, -1);
}

/// P2-13.5 golden: the 8 sources × 6 mixes × 10 s scenario's per-tick PCM
/// hashes equal the C build's (the `hashmix` lines of the committed vector,
/// produced by `gen/audiomix_runner.c`'s `hash_mixes` — FNV-1a-64 over the
/// active mix region). Also asserted here as a dedicated check so the
/// done-when is explicit: every one of the 469 tick hashes matches.
#[test]
fn golden_8x6_10s_hashes() {
    let expected = std::fs::read_to_string(conformance_path(&[
        "vectors",
        "audiomix",
        "60_golden_8x6_10s.expected",
    ]))
    .expect("golden vector");
    let got = replay("60_golden_8x6_10s");
    let exp_hashes: Vec<&str> = expected
        .lines()
        .filter(|l| l.starts_with("hashmix "))
        .map(|l| l.trim_start_matches("hashmix "))
        .collect();
    let got_hashes: Vec<&str> = got
        .lines()
        .filter(|l| l.starts_with("hashmix "))
        .map(|l| l.trim_start_matches("hashmix "))
        .collect();
    assert_eq!(
        exp_hashes.len(),
        469,
        "the golden covers 469 ticks (10 s at 48 kHz)"
    );
    assert_eq!(got_hashes.len(), exp_hashes.len(), "tick hash count");
    for (i, (e, g)) in exp_hashes.iter().zip(&got_hashes).enumerate() {
        assert_eq!(e, g, "tick {i} PCM hash differs from the C build");
    }
}
