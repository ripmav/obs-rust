//! Audio maths (P2-07.1): the dB conversion helpers of
//! `libobs/media-io/audio-math.h`.
//!
//! Ported verbatim from the pinned OBS 33.0.1 checkout:
//! `libobs/media-io/audio-math.h` (43 lines) — [`mul_to_db`] and
//! [`db_to_mul`] — as specified by S-013 R10. Both are `static inline` in
//! C: they are **ported** here (not FFI-linked); the conformance runner
//! (`test/conformance/gen/mediaconv_runner.c`) compiles the same header
//! into the C reference, and the ref-dump golden section
//! (`test/golden/ref-dump/media.golden`, `# media/audio-math`) is generated
//! from it.
//!
//! ## R10 edge semantics (all in `f32`)
//!
//! - `mul_to_db(m) = (m == 0.0) ? -inf : 20 * log10f(m)`:
//!   - `0` **and `-0`** → `-inf` (the C `== 0.0f` test catches `-0.0`),
//!   - negative `m` (and `-inf`) → `NaN` (`log10f` domain error),
//!   - `+inf` → `+inf` (`log10f(+inf) = +inf`), `NaN` → `NaN`,
//!   - subnormal `m` still converts (`log10f` handles subnormals; the
//!     result is finite, e.g. `1e-44` → ≈ -880.17).
//! - `db_to_mul(db) = isfinite(db) ? powf(10, db / 20) : 0`:
//!   - every non-finite `db` (`+inf`, `-inf`, `NaN`) → `0`,
//!   - large finite `db` overflows to `+inf` (the `f32` boundary is
//!     `db/20 > log10(F32_MAX)` ≈ 38.53, i.e. `db` ≳ 770.63),
//!   - very negative finite `db` underflows to `0` (round-to-nearest
//!     zeroes only below half the smallest `f32` subnormal, `2^-150`,
//!     i.e. `db` ≲ -903.09; normal → subnormal from `db` ≈ -758.6 down).
//!     The band -903.09 < `db` < -897.07 still yields the smallest
//!     subnormal `2^-149` (e.g. `db` = -897.6 → 1.32e-45, which rounds
//!     up to `1.40129846e-45`; the golden's `db_to_mul -900` line is that).
//!
//! ## Tolerance (S-013 §2)
//!
//! The results come from the platform libm (`log10f` / `powf`): conformance
//! compares them with **relative or absolute tolerance 1e-6**; `-0` equals
//! `0`; `nan`, `inf`, `-inf` must match exactly. The exactness-critical
//! paths (the `m == 0` ternary, the `isfinite` guard, the `+inf`/`NaN`
//! propagations, the `powf` overflow/underflow to `inf`/`0`) are structural
//! — every conforming libm produces the same bits there.
//!
//! Consumers: the audio filters (gain / eq / compressor / limiter / …,
//! `plugins/obs-filters/*`) and `obs-audio-controls.c` convert slider
//! positions with these two helpers; the port lands here first (pure maths,
//! no FFI) as P2-07.

/// C `mul_to_db` (`media-io/audio-math.h`, `static inline`).
///
/// `(mul == 0.0f) ? -INFINITY : (20.0f * log10f(mul))` — `0`/`-0` → `-inf`,
/// negative (and `-inf`) → `NaN`, `+inf` → `+inf`, `NaN` → `NaN`.
#[must_use]
pub fn mul_to_db(mul: f32) -> f32 {
    // The C `== 0.0f` test catches `-0.0` too (IEEE: `-0.0 == 0.0`); every
    // other value goes through `log10`, which is `NaN` for negative inputs
    // and `+inf` for `+inf` (the C expression order is preserved: the
    // multiply happens in `f32`, like `20.0f * log10f(mul)`).
    if mul == 0.0 {
        f32::NEG_INFINITY
    } else {
        20.0 * mul.log10()
    }
}

/// C `db_to_mul` (`media-io/audio-math.h`, `static inline`).
///
/// `isfinite((double)db) ? powf(10.0f, db / 20.0f) : 0.0f` — every
/// non-finite `db` → `0`; large finite `db` overflows to `+inf`, very
/// negative finite `db` underflows to `0`.
#[must_use]
pub fn db_to_mul(db: f32) -> f32 {
    // The C `(double)` cast cannot change finiteness (a finite `f32` is
    // finite in `f64` and back), so the guard is the `f32` test itself.
    // `db / 20.0` is `f32` division (like the C `db / 20.0f`) and the
    // exponentiation is `powf` in `f32`.
    if db.is_finite() {
        10.0f32.powf(db / 20.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The S-013 §2 comparison rule for the dB maths: `nan` / `inf` / `-inf`
    /// match exactly (`-0` equals `0` falls out of the finite path), finite
    /// values compare with relative or absolute tolerance 1e-6 (the results
    /// come from the platform libm).
    fn db_close(a: f32, b: f32) -> bool {
        if a.is_nan() || b.is_nan() {
            return a.is_nan() && b.is_nan();
        }
        if a.is_infinite() || b.is_infinite() {
            return a == b;
        }
        (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0)
    }

    fn assert_close(a: f32, b: f32, what: &str) {
        assert!(db_close(a, b), "{what}: {a:?} vs expected {b:?}");
    }

    // ------------------------------------------------------------ R10 edges

    /// S-013 R10: `mul_to_db(0)` → `-inf` (and `-0` → `-inf`: the C
    /// `== 0.0f` test catches the signed zero). Structural: no libm.
    #[test]
    fn mul_to_db_zero_is_negative_infinity() {
        assert_eq!(mul_to_db(0.0), f32::NEG_INFINITY);
        assert_eq!(mul_to_db(-0.0), f32::NEG_INFINITY);
    }

    /// S-013 R10: negative `mul` → `NaN` (`log10` domain error), `-inf` →
    /// `NaN`, `NaN` → `NaN`.
    #[test]
    fn mul_to_db_negative_and_non_finite() {
        assert!(mul_to_db(-1.0).is_nan());
        assert!(mul_to_db(-0.5).is_nan());
        assert!(mul_to_db(f32::NEG_INFINITY).is_nan());
        assert!(mul_to_db(f32::NAN).is_nan());
    }

    /// S-013 R10: `mul_to_db(+inf)` → `+inf` (`log10f(+inf) = +inf`).
    #[test]
    fn mul_to_db_positive_infinity() {
        assert_eq!(mul_to_db(f32::INFINITY), f32::INFINITY);
    }

    /// S-013 R10: `db_to_mul` of every non-finite `db` (`+inf`, `-inf`,
    /// `NaN`) → `0`. Structural: the `isfinite` guard, no libm.
    #[test]
    fn db_to_mul_non_finite_is_zero() {
        assert_eq!(db_to_mul(f32::INFINITY), 0.0);
        assert_eq!(db_to_mul(f32::NEG_INFINITY), 0.0);
        assert_eq!(db_to_mul(f32::NAN), 0.0);
    }

    /// S-013 R10: a large finite `db` overflows `powf` to `+inf`; a very
    /// negative one underflows to `0` (both below the `f32` range limits).
    #[test]
    fn db_to_mul_overflow_and_underflow() {
        assert_eq!(db_to_mul(1000.0), f32::INFINITY);
        assert_eq!(db_to_mul(f32::MAX), f32::INFINITY);
        assert_eq!(db_to_mul(-1000.0), 0.0);
        assert_eq!(db_to_mul(-f32::MAX), 0.0);
        // The `f32` overflow boundary: db/20 ≈ 38.53 → db ≈ 770.63.
        assert!(db_to_mul(770.0).is_finite());
        assert_eq!(db_to_mul(771.0), f32::INFINITY);
    }

    // ------------------------------------------------------------- anchors

    /// Decimal anchors from the C golden (`# media/audio-math`: the
    /// `42-audio-db` vector lines plus the grid's subnormal point) —
    /// compared with the S-013 §2 tolerance (platform libm).
    #[test]
    #[allow(clippy::excessive_precision)] // golden-pinned decimal literals (the %.9g golden values)
    fn mul_to_db_anchors() {
        assert_eq!(mul_to_db(1.0), 0.0); // log10(1) = 0 exactly, everywhere
        assert_close(mul_to_db(0.5), -6.02060032, "mul_to_db(0.5)");
        assert_close(mul_to_db(2.0), 6.02060032, "mul_to_db(2.0)");
        assert_close(mul_to_db(10.0), 20.0, "mul_to_db(10.0)");
        assert_close(mul_to_db(0.1), -20.0, "mul_to_db(0.1)");
        assert_close(mul_to_db(0.001), -60.0, "mul_to_db(0.001)");
        assert_close(mul_to_db(1e-30), -600.0, "mul_to_db(1e-30)");
        assert_close(mul_to_db(100.0), 40.0, "mul_to_db(100.0)");
        // Subnormal inputs still convert (log10 handles subnormals);
        // the literal is the golden's %.9g value (grid line, media.golden).
        assert_close(mul_to_db(1e-44), -880.167358, "mul_to_db(1e-44)");
    }

    #[test]
    #[allow(clippy::excessive_precision)] // vector-pinned decimal literals (the %.9g golden values)
    fn db_to_mul_anchors() {
        assert_eq!(db_to_mul(0.0), 1.0); // powf(10, 0) = 1 exactly
        assert_close(db_to_mul(-6.0), 0.501187205, "db_to_mul(-6.0)");
        assert_close(db_to_mul(6.0), 1.99526238, "db_to_mul(6.0)");
        // powf(10, 1) = 10 and powf(10, 2) = 100 on every mainstream libm,
        // but that exactness is a *libm* property, not a port property —
        // S-013 §2 only promises 1e-6 here, and the tests run on all three
        // CI OSes (a strict assert_eq would be a latent flake). The
        // exact-in-any-formulation anchors stay assert_eq (mul_to_db(1) ==
        // 0, db_to_mul(0) == 1: log(1) = 0, x^0 = 1).
        assert_close(db_to_mul(20.0), 10.0, "db_to_mul(20.0)");
        assert_close(db_to_mul(-20.0), 0.100000001, "db_to_mul(-20.0)");
        assert_close(db_to_mul(-60.0), 0.00100000005, "db_to_mul(-60.0)");
        assert_close(db_to_mul(3.0103), 1.41421354, "db_to_mul(3.0103)");
        assert_close(db_to_mul(-96.0), 1.58489256e-05, "db_to_mul(-96.0)");
        assert_close(db_to_mul(40.0), 100.0, "db_to_mul(40.0)");
    }

    /// Round trip on the normal-`f32` range: `db_to_mul(mul_to_db(m)) ≈ m`
    /// and `mul_to_db(db_to_mul(d)) ≈ d` (the subnormal / overflow edges are
    /// lossy by construction and covered by the edge tests above).
    #[test]
    fn roundtrip() {
        for k in -20..=20 {
            let m = 10.0f32.powf(k as f32 / 4.0); // 1e-5 .. 1e5, quarter-decade grid
            if m.is_subnormal() || !m.is_finite() {
                continue;
            }
            let d = mul_to_db(m);
            let m2 = db_to_mul(d);
            assert_close(m2, m, "roundtrip mul {m:?} (db {d:?})");
        }
        for d in [
            -100.0f32, -60.0, -20.0, -6.0, 0.0, 3.0103, 6.0, 20.0, 60.0, 100.0,
        ] {
            let m = db_to_mul(d);
            let d2 = mul_to_db(m);
            assert_close(d2, d, "roundtrip db {d:?} (mul {m:?})");
        }
    }

    // ------------------------------------------- mini script runner (P2-07.2)
    //
    // Replays the dB-maths commands of the committed mediaconv script
    // `test/conformance/scripts/mediaconv/42-audio-db.script` through the
    // port and diffs against the committed C vector
    // `test/conformance/vectors/mediaconv/42-audio-db.expected` (the same
    // replay pattern as the `convert.rs` / `frame.rs` vector tests). The
    // comparison follows the rule the script header + S-013 §2 document for
    // this vector: relative or absolute tolerance 1e-6, `nan`/`inf`/`-inf`
    // exact, `-0` equals `0`.

    const VECTOR_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/conformance");

    fn read_file(path: String) -> String {
        std::fs::read_to_string(&path).unwrap_or_else(|e| {
            panic!("reading {path}: {e} (the conformance vectors are committed to the repo)")
        })
    }

    /// Tokenises one script line like `script_tokenize` (whitespace
    /// separated; a token starting with `#` ends the line — the scripts only
    /// use whole-line comments).
    fn tokenize(line: &str) -> Vec<String> {
        let mut out = Vec::new();
        for tok in line.split_whitespace() {
            if tok.starts_with('#') {
                break;
            }
            out.push(tok.to_string());
        }
        out
    }

    /// The runner's input conversion: `float v = (float)strtod(sl->argv[1],
    /// NULL)` — parse as `f64`, then narrow to `f32` (the double rounding
    /// the C does; the script tokens are short decimals, so this is the same
    /// `f32` every platform's `strtod` produces).
    fn script_f32(tok: &str) -> f32 {
        tok.parse::<f64>()
            .unwrap_or_else(|e| panic!("parsing script token {tok:?}: {e}")) as f32
    }

    /// The vector line format `<cmd> <input>: <value>` — splits into the
    /// echoed prefix and the parsed result.
    fn split_expected(line: &str) -> (String, f32) {
        let (prefix, value) = line
            .split_once(": ")
            .unwrap_or_else(|| panic!("vector line {line:?} has no \": \" separator"));
        let value = value
            .parse::<f32>()
            .unwrap_or_else(|e| panic!("parsing vector value {value:?}: {e}"));
        (prefix.to_string(), value)
    }

    #[test]
    fn audio_db_vector_42() {
        let script = read_file(format!("{VECTOR_DIR}/scripts/mediaconv/42-audio-db.script"));
        let expected = read_file(format!(
            "{VECTOR_DIR}/vectors/mediaconv/42-audio-db.expected"
        ));

        // The runner prints one line per command; comment lines print nothing.
        let commands: Vec<Vec<String>> = script
            .lines()
            .map(tokenize)
            .filter(|argv| !argv.is_empty())
            .collect();
        let expected_lines: Vec<&str> = expected.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(
            commands.len(),
            expected_lines.len(),
            "script command count != vector line count"
        );

        for (argv, exp) in commands.iter().zip(expected_lines.iter()) {
            assert_eq!(
                argv.len(),
                2,
                "script line needs exactly 2 tokens: {argv:?}"
            );
            let (cmd, input) = (&argv[0], &argv[1]);
            let v = script_f32(input);
            let actual = match cmd.as_str() {
                "mul_to_db" => mul_to_db(v),
                "db_to_mul" => db_to_mul(v),
                other => panic!("unsupported command '{other}' (the runner's cmd_db set)"),
            };
            let (prefix, want) = split_expected(exp);
            assert_eq!(
                prefix,
                format!("{cmd} {input}"),
                "vector line does not echo the script command"
            );
            assert!(
                db_close(actual, want),
                "{cmd} {input}: port {actual:?} != C vector {want:?}"
            );
        }
        assert_eq!(
            commands.len(),
            27,
            "42-audio-db has 27 commands (13 mul + 14 db)"
        );
    }
}
