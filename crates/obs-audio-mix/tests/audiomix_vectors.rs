//! The audiomix conformance replay (P2-13): the in-scope vectors of
//! `test/conformance/scripts/audiomix/` replayed through the real
//! `obs_audio_mix` code (the [`common`] harness is a port of the C runner's
//! script loop) and compared against the committed C-generated vectors
//! (`test/conformance/vectors/audiomix/*.expected`) — **byte-for-byte**,
//! except the curve-converted f32 outputs of the fader-curve vectors
//! (40–46), which carry a few-ULP relative tolerance because the f32
//! curve arithmetic is platform-dependent (see [`CURVE_REL_TOL`]).
//!
//! Scope (the P2-13 + P2-14 done-whens):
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
//! - P2-14.1 (fader curves): `40_fader_curve_cubic`, `41_fader_curve_iec`
//!   (Q-5), `42_fader_curve_log`, `43_fader_state`, `44_fader_source`
//!   (R46–R48), `45_fader_ignore_quirk` (Q-6 + Q-3) and the 1001-point
//!   golden `46_fader_curve_1001`.
//! - P2-14.2/.3/.4 (volmeter + goldens): `50_volmeter_basic` (the sine
//!   done-when), `51_volmeter_peak_types` (the true-peak done-when),
//!   `52_volmeter_framecount` + `53_volmeter_channels` (Q-4),
//!   `54_volmeter_callbacks`, `55_volmeter_muted_flag` and
//!   `56_volmeter_unaligned_quirk` (D-1 — the port treats every plane as
//!   aligned; the vector does not compare the values).
//!
//! The remaining audiomix scripts are **deferred** (each with the owning
//! subtask — see `docs/tests/obs-audio-mix-mixer.md`): the ingestion /
//! resampler / balance / filter / PTT scripts (30–36, 38, 39 — P4-05 /
//! P2-16 / P2-06.2) and the volume-and-render-command scripts (11, 15, 17
//! — the P2-16 kernels; the action machinery they need *is* ported for
//! Q-1).
//!
//! Log lines: the spec's tolerance compares log *levels* only; this harness
//! compares the full `log <level> <message>` text (the port reproduces the
//! C format strings exactly — the stricter check subsumes the tolerance).

mod common;

use std::path::PathBuf;

use common::{Harness, pf, tokenize};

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
            "fader_new" => h.cmd_fader_new(&a),
            "fader_set" => h.cmd_fader_set(&a),
            "fader_get" => h.cmd_fader_get(&a),
            "fader_null" => h.cmd_fader_null(),
            "fader_conv" => h.cmd_fader_conv(&a),
            "fader_attach" => h.cmd_fader_attach(&a),
            "fader_detach" => h.cmd_fader_detach(&a),
            "fader_destroy" => h.cmd_fader_destroy(&a),
            "fader_cb" => h.cmd_fader_cb(&a),
            "meter_new" => h.cmd_meter_new(&a),
            "meter_attach" => h.cmd_meter_attach(&a),
            "meter_detach" => h.cmd_meter_detach(&a),
            "meter_destroy" => h.cmd_meter_destroy(&a),
            "meter_type" => h.cmd_meter_type(&a),
            "meter_channels" => h.cmd_meter_channels(&a),
            "meter_cb" => h.cmd_meter_cb(&a),
            "meter_feed" => h.cmd_meter_feed(&a),
            "meter_misaligned" => h.cmd_meter_misaligned(&a),
            "sig_halve" => h.cmd_sig_halve(&a),
            other => panic!("{name}.script line {}: unknown command {other}", lineno + 1),
        }
    }
    h.output()
}

/// The fader-curve vectors (P2-14.1, 40–46) — the only audiomix vectors
/// whose goldens embed f32 **curve-conversion** outputs. Every other
/// vector stays byte-exact: the mixer replays (10–37) and the 8x6 golden
/// (60) carry no curve conversions, and the volmeter goldens (50–56) never
/// touch a fader (they measure the raw source planes — no `powf`/`log10f`/
/// `cbrtf` in their values; they are byte-exact on every platform).
const CURVE_VECTORS: &[&str] = &[
    "40_fader_curve_cubic",
    "41_fader_curve_iec",
    "42_fader_curve_log",
    "43_fader_state",
    "44_fader_source",
    "45_fader_ignore_quirk",
    "46_fader_curve_1001",
];

/// The curve conversions go through **libm** — `cbrtf` in
/// `cubic_db_to_def`, `powf` in `db_to_mul` / `log_def_to_db`, `log10f` in
/// `mul_to_db` / `log_db_to_def` (the Rust port in `fader.rs` and the C
/// reference in `obs-audio-controls.c` use identical expressions — the IEC
/// curve is pure arithmetic and matches bit-for-bit on every platform).
/// libm is **not correctly rounded**: the f32 result of e.g. `cbrtf` /
/// `powf` differs by ~1 ULP between glibc (where the committed `.expected`
/// goldens were generated — Linux) and the macOS/Windows libm. The C
/// reference itself rounds differently on those platforms (the Rust port
/// matches the C on the same platform), so the goldens are Linux-specific
/// and a byte-exact f32 curve comparison is not achievable across
/// platforms — the CI-fix round confirmed exactly this: macOS failed
/// `vector_46` on the cubic `conv 0 db -96.1` (`0.0250226557` vs
/// `0.0250226539`, 1 ULP — `cbrtf`) and the log `conv 2 def 0.267`
/// (`-41.8707581` vs `-41.8707619`, 1 ULP — `powf`); Windows failed
/// `vector_40/43/44/45/46` on the cubic `cbrtf` outputs (the `conv` results
/// and the `fader_get` `def=` values), while the pure-arithmetic IEC vector
/// `41` passed everywhere.
///
/// The fix: compare the curve-derived numeric outputs with a small
/// **relative** tolerance — `CURVE_REL_TOL` ≈ 8 f32 ULP (1 ULP ≈ 1.19e-7
/// relative) — which absorbs the 1-ULP platform drift while any genuine
/// arithmetic/branch/constant bug (differences of many ULP or more) still
/// fails. The specials (`-inf` / `inf` / `nan` / `0`) must still match
/// exactly, and every non-numeric token (command words, tags, ids, echoed
/// script inputs, the integer counters — `ret=`, `pending=`, `actions=`,
/// …) stays byte-exact. The curve-derived fields loosened: the `conv`
/// result, the `fader_get` `db`/`def`/`mul` getters and the `fader_cb` dB
/// (each a `powf`/`log10f`/`cbrtf` output) and the `state` line's
/// `vol`/`user_vol` (the `db_to_mul` outputs the fader writes to the
/// source).
const CURVE_REL_TOL: f64 = 1e-6;

/// One curve-derived f32 token: the specials (`-inf`, `inf`, `nan`, `0`)
/// must match exactly; finite values compare within `CURVE_REL_TOL`
/// relative.
fn curve_value_eq(expected: &str, got: &str) -> bool {
    if expected == got {
        return true;
    }
    match (expected.parse::<f32>(), got.parse::<f32>()) {
        (Ok(e), Ok(g)) if e.is_finite() && g.is_finite() => {
            let (e, g) = (f64::from(e), f64::from(g));
            (e - g).abs() <= CURVE_REL_TOL * e.abs().max(g.abs())
        }
        // A special that did not string-match (e.g. `-inf` vs `0`) or a
        // non-numeric token: no tolerance.
        _ => false,
    }
}

/// A `key=value` token: the key matches byte-exactly; the value gets the
/// curve tolerance when the key is one of the curve-conversion outputs
/// (`db`/`def`/`mul` — the fader getters, `vol`/`user_vol` — the `state`
/// line's volumes), else it stays byte-exact (the integer counters —
/// `ret`, `pending`, `actions`, …).
fn curve_kv_eq(expected: &str, got: &str) -> bool {
    let (Some((ek, ev)), Some((gk, gv))) = (expected.split_once('='), got.split_once('=')) else {
        return expected == got;
    };
    if ek != gk {
        return false;
    }
    if matches!(ek, "db" | "def" | "mul" | "vol" | "user_vol") {
        curve_value_eq(ev, gv)
    } else {
        ev == gv
    }
}

/// One line of a curve vector: the command word and the line shape must
/// match; the curve-derived numeric outputs compare with the curve
/// tolerance (see [`CURVE_REL_TOL`]), every other token byte-exact. Any
/// other line shape (`fader_new`, `fader_set`, `fader_attach`, `fader_null`,
/// …) falls back to byte-exact.
fn curve_line_eq(expected: &str, got: &str) -> bool {
    let e: Vec<&str> = expected.split(' ').collect();
    let g: Vec<&str> = got.split(' ').collect();
    if e.len() != g.len() || e[0] != g[0] {
        return false;
    }
    match e[0] {
        // `conv <type> <def|db> <input> -> <output>` — the type/kind/input
        // are echoed script tokens (byte-exact); the output is the curve
        // conversion (tolerant).
        "conv" => {
            e.len() == 6
                && e[1] == g[1]
                && e[2] == g[2]
                && e[3] == g[3]
                && e[4] == g[4]
                && curve_value_eq(e[5], g[5])
        }
        // `fader_get <id> db=<db> def=<def> mul=<mul>` — the id is
        // byte-exact; the three getters are curve outputs (tolerant).
        "fader_get" => {
            e.len() == 5
                && e[1] == g[1]
                && curve_kv_eq(e[2], g[2])
                && curve_kv_eq(e[3], g[3])
                && curve_kv_eq(e[4], g[4])
        }
        // `fader_cb <tag> <db>` — the tag is a script token; the dB is a
        // `mul_to_db` output (tolerant).
        "fader_cb" => e.len() == 3 && e[1] == g[1] && curve_value_eq(e[2], g[2]),
        // `state <src> key=value ...` — the source name and the integer
        // fields are byte-exact; `vol`/`user_vol` are curve outputs
        // (tolerant, via `curve_kv_eq`).
        "state" => {
            e.len() >= 2
                && e[1] == g[1]
                && e[2..]
                    .iter()
                    .zip(&g[2..])
                    .all(|(ek, gk)| curve_kv_eq(ek, gk))
        }
        // Everything else: byte-exact.
        _ => expected == got,
    }
}

/// Compare one vector against its committed `.expected` (byte-for-byte;
/// the curve vectors' curve-derived f32 outputs carry the small platform
/// tolerance — see [`CURVE_REL_TOL`]; on mismatch report the first
/// differing line with context).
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
    let tolerant = CURVE_VECTORS.contains(&name);
    // The curve vectors: a run whose only differences are within the curve
    // tolerance passes (the f32 curve arithmetic is platform-dependent —
    // see [`CURVE_REL_TOL`]).
    if tolerant
        && exp_lines.len() == got_lines.len()
        && exp_lines
            .iter()
            .zip(&got_lines)
            .all(|(e, g)| curve_line_eq(e, g))
    {
        return;
    }
    let lines_differ = |e: &str, g: &str| {
        if tolerant {
            !curve_line_eq(e, g)
        } else {
            e != g
        }
    };
    let mut msg = format!("vector {name}: output differs from the C reference\n");
    let n = exp_lines.len().max(got_lines.len());
    let mut shown = 0;
    for i in 0..n {
        let e = exp_lines.get(i).copied().unwrap_or("<eof>");
        let g = got_lines.get(i).copied().unwrap_or("<eof>");
        if lines_differ(e, g) {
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
    if shown == 0 {
        // Only reachable when the line counts differ (every same-index line
        // pair passed the tolerance).
        msg.push_str(&format!(
            "  line counts differ: expected {} lines, got {}\n",
            exp_lines.len(),
            got_lines.len()
        ));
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

// P2-14.1 — the fader curves (R45–R49) + the 1001-point golden.
vector_test!(vector_40_fader_curve_cubic, "40_fader_curve_cubic");
vector_test!(vector_41_fader_curve_iec, "41_fader_curve_iec");
vector_test!(vector_42_fader_curve_log, "42_fader_curve_log");
vector_test!(vector_43_fader_state, "43_fader_state");
vector_test!(vector_44_fader_source, "44_fader_source");
vector_test!(vector_45_fader_ignore_quirk, "45_fader_ignore_quirk");
vector_test!(vector_46_fader_curve_1001, "46_fader_curve_1001");

// P2-14.2/.3/.4 — the volmeters (R50–R55, §6.2, Q-4, D-1).
vector_test!(vector_50_volmeter_basic, "50_volmeter_basic");
vector_test!(vector_51_volmeter_peak_types, "51_volmeter_peak_types");
vector_test!(vector_52_volmeter_framecount, "52_volmeter_framecount");
vector_test!(vector_53_volmeter_channels, "53_volmeter_channels");
vector_test!(vector_54_volmeter_callbacks, "54_volmeter_callbacks");
vector_test!(vector_55_volmeter_muted_flag, "55_volmeter_muted_flag");
vector_test!(
    vector_56_volmeter_unaligned_quirk,
    "56_volmeter_unaligned_quirk"
);

/// The curve tolerance (P2-14 CI-fix): accepts the observed ~1-ULP
/// platform drift — the exact failing pairs from the macOS/Windows CI logs —
/// and rejects a genuine difference (a wrong formula/branch/constant
/// differs by many ULP; the specials must match exactly; the integer
/// fields and the echoed script tokens stay byte-exact).
#[test]
#[allow(
    // The pinned values are the CI logs' `%.9g` tokens (9 significant
    // digits — the exact f32 round-trip of the platform-drift pairs; see
    // `CURVE_REL_TOL`).
    clippy::excessive_precision
)]
fn curve_tolerance_pins_the_platform_drift() {
    // The actual CI-failing pairs (1 ULP each):
    // macOS 46 — cubic `cbrtf` + log `powf`:
    assert!(curve_value_eq("0.0250226557", "0.0250226539")); // conv 0 db -96.1
    assert!(curve_value_eq("-41.8707581", "-41.8707619")); // conv 2 def 0.267
    // Windows 40/43/44/45 — the cubic `cbrtf` outputs:
    assert!(curve_value_eq("0.891250908", "0.891250968")); // conv 0 db -3
    assert!(curve_line_eq(
        "fader_get 0 db=-6.02060032 def=0.793700516 mul=0.49999997",
        "fader_get 0 db=-6.02060032 def=0.793700457 mul=0.49999997"
    ));
    // ±1 ULP at other magnitudes (computed, printed with the runner's %.9g).
    for v in [0.001f32, 0.5, 0.794328213, 96.0, 1.58489256e-5] {
        let up = f32::from_bits(v.to_bits() + 1);
        let down = f32::from_bits(v.to_bits() - 1);
        assert!(curve_value_eq(&pf(up), &pf(v)), "1 ULP up at {v}");
        assert!(curve_value_eq(&pf(down), &pf(v)), "1 ULP down at {v}");
    }
    // The specials match only exactly.
    assert!(curve_value_eq("-inf", "-inf"));
    assert!(curve_value_eq("nan", "nan"));
    assert!(!curve_value_eq("-inf", "0"));
    assert!(!curve_value_eq("inf", "-inf"));
    // A genuine difference fails (a wrong curve is never within 8 ULP).
    assert!(!curve_value_eq("0.5", "0.50001"));
    assert!(!curve_value_eq("1", "2"));
    // The curve getters are tolerant only within the tolerance (a wrong
    // branch/segment is off by far more than 8 ULP):
    assert!(!curve_line_eq(
        "fader_get 0 db=-6 def=1 mul=1",
        "fader_get 0 db=-6 def=1 mul=2"
    ));
    // The integer fields and the other line shapes stay byte-exact:
    assert!(!curve_line_eq(
        "fader_set 0 db ret=1",
        "fader_set 0 db ret=0"
    ));
    assert!(!curve_line_eq(
        "state a vol=1 user_vol=0.251188636 actions=2",
        "state a vol=1 user_vol=0.251188636 actions=3"
    ));
    // The echoed conv input stays byte-exact (a wrong echo is a bug).
    assert!(!curve_line_eq(
        "conv 0 db -96.1 -> 0.0250226557",
        "conv 0 db -96.2 -> 0.0250226539"
    ));
    // A real `state` curve drift (the `user_vol` powf output) passes:
    assert!(curve_line_eq(
        "state a vol=1 user_vol=0.251188636 actions=2",
        "state a vol=1 user_vol=0.251188621 actions=2"
    ));
}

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
