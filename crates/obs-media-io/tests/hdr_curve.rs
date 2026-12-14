//! P2-05.3: PQ/HLG 256-point curve golden + tonemap-constant table.
//!
//! `test/golden/hdr-curve.golden` holds, per curve section, the 256 values
//! of the `obs_media_io::hdr` channel functions sampled at `u = i/255`
//! (`i = 0..=255`), printed `{:.17}` (round-trips `f64`), plus the header of
//! constants transcribed from `libobs/data/color.effect` (S-053 R40/R41).
//! The golden is generated from the Rust formulas (there is no C source —
//! the shader does this maths on the GPU), so the test regenerates the file
//! and compares it against the committed golden:
//!
//! ```text
//! HDR_GOLDEN_REGEN=1 cargo nextest run -p obs-media-io --test hdr_curve
//! ```
//!
//! Regeneration is deterministic on a given platform (pure `f64` arithmetic,
//! fixed format). The PQ/HLG curves use `log2`/`powf`/`exp2`/`ln`, whose libm
//! results differ by ~1 ULP across glibc / MSVC / libsystem (measured 2026-12:
//! 1 ULP on macOS and Windows vs the Linux-generated golden, in a handful of
//! the 1024 curve points), so a byte-exact cross-platform compare is not
//! portable. The comparison is therefore ULP-tolerant on the numeric lines
//! (the header / section lines stay byte-exact); P2-05.3's "byte-identical
//! re-run" holds on the generating platform, cross-platform it is ULP-stable.

use obs_media_io::hdr::{
    hlg_to_linear_channel, linear_to_hlg_channel, linear_to_st2084_channel,
    st2084_to_linear_channel,
};

const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../test/golden/hdr-curve.golden"
);

const POINTS: u32 = 256;

/// Regenerate the golden text. Pure + deterministic: same inputs, same
/// bytes on every run (and on every platform with an IEEE-754 `f64` libm —
/// `{:.17}` exposes the last bit, so an exotic-libm mismatch would show up
/// as a diff rather than pass silently).
fn regenerate() -> String {
    let mut out = String::new();
    out.push_str("# hdr/curve golden (P2-05.1/.3) — obs-media-io::hdr\n");
    out.push_str("# SMPTE ST 2084 PQ + BT.2100 HLG channel curves, f64, sampled\n");
    out.push_str("# at u = i/255, i = 0..=255, one value per line, format {:.17}.\n");
    out.push_str("# Generated from the Rust formulas (libobs has no CPU-side PQ/HLG\n");
    out.push_str("# maths; the constants are transcribed from libobs/data/color.effect,\n");
    out.push_str("# spec S-053 R40/R41). Regenerate with HDR_GOLDEN_REGEN=1.\n");
    out.push_str("#\n");
    out.push_str("# constants pinned by color.effect:\n");
    out.push_str("#   st2084: m1=0.1593017578 m2=78.84375 c1=0.8359375 c2=18.8515625 c3=18.6875\n");
    out.push_str("#   hlg:    alpha=0.28466892 beta=0.17883277 gamma=0.55991073\n");
    out.push_str("#   hlg luma weights: 0.2627 0.678 0.0593 (sum 1)\n");
    out.push_str("#\n");
    out.push_str("# tonemap constants (P2-05.2, sdr-on-hdr / hdr-tonemap filters,\n");
    out.push_str("# color.effect + graphics/srgb.h; documented in src/hdr.rs):\n");
    out.push_str("#   srgb decode: u <= 0.04045 ? u/12.92 : ((u+0.055)/1.055)^2.4\n");
    out.push_str("#   srgb encode: u <= 0.0031308 ? 12.92*u : 1.055*u^(1/2.4) - 0.055\n");
    out.push_str("#   reinhard: rgb /= rgb+1; saturate; pow(1/2.4); srgb_nonlinear_to_linear\n");
    out.push_str("#   rec709_to_rec2020 rows:\n");
    out.push_str("#     0.62740389593469903 0.3292830383778837 0.043313065687417225\n");
    out.push_str("#     0.069097289358232075 0.91954039507545871 0.011362315566309178\n");
    out.push_str("#     0.01639143887515028 0.088013307877225749 0.89559525324762401\n");
    out.push_str("#   rec2020_to_rec709 rows:\n");
    out.push_str("#     1.6604910021084345 -0.58764113878854951 -0.072849863319884883\n");
    out.push_str("#     -0.12455047452159074 1.1328998971259603 -0.0083494226043694768\n");
    out.push_str("#     -0.018150763354905303 -0.10057889800800739 1.1187296613629127\n");

    let sections: [(&str, &dyn Fn(f64) -> f64); 4] = [
        ("st2084_to_linear_channel", &st2084_to_linear_channel),
        ("linear_to_st2084_channel", &linear_to_st2084_channel),
        ("hlg_to_linear_channel", &hlg_to_linear_channel),
        ("linear_to_hlg_channel", &linear_to_hlg_channel),
    ];
    for (name, f) in sections {
        out.push('\n');
        out.push_str("# ");
        out.push_str(name);
        out.push('\n');
        for i in 0..POINTS {
            let u = f64::from(i) / 255.0;
            out.push_str(&format!("{:.17}\n", f(u)));
        }
    }
    out
}

/// Tolerance for the libm ULP drift in the curve values. The PQ/HLG curves use
/// `log2`/`powf`/`exp2`/`ln`, whose results differ by ~1 ULP across libm
/// implementations (measured: 1 ULP on macOS and Windows vs the Linux golden).
/// Real formula/transcription errors are factor-level (≥1e15 ULP), far above
/// this, so a small budget is both safe and portable.
const MAX_GOLDEN_ULP: u64 = 8;

/// Number of representable `f64` steps between two finite values. Curve values
/// are non-negative, where the magnitude bit pattern is monotonic in value.
fn ulp_diff(a: f64, b: f64) -> u64 {
    if a == b {
        return 0;
    }
    a.abs().to_bits().abs_diff(b.abs().to_bits())
}

#[test]
fn hdr_curve_golden_matches() {
    let want = regenerate();
    if std::env::var_os("HDR_GOLDEN_REGEN").is_some() {
        std::fs::write(GOLDEN, &want)
            .unwrap_or_else(|e| panic!("write {}: {e}", std::path::Path::new(GOLDEN).display()));
        eprintln!("regenerated {}", std::path::Path::new(GOLDEN).display());
        return;
    }
    let got = std::fs::read_to_string(GOLDEN)
        .unwrap_or_else(|e| panic!("read {}: {e}", std::path::Path::new(GOLDEN).display()));
    let gl: Vec<&str> = got.lines().collect();
    let wl: Vec<&str> = want.lines().collect();
    assert_eq!(
        gl.len(),
        wl.len(),
        "hdr-curve.golden line count differs: got {} want {}",
        gl.len(),
        wl.len()
    );
    let mut worst = (0u64, 0usize);
    for (i, (g, w)) in gl.iter().copied().zip(wl).enumerate() {
        if w.starts_with('#') || w.is_empty() {
            assert_eq!(
                g,
                w,
                "hdr-curve.golden header/section line {} differs",
                i + 1
            );
        } else {
            let gf: f64 = g.parse().unwrap_or_else(|e| {
                panic!("hdr-curve.golden line {} is not an f64 ({g:?}): {e}", i + 1)
            });
            let wf: f64 = w.parse().unwrap_or_else(|e| {
                panic!("hdr-curve.golden line {} is not an f64 ({w:?}): {e}", i + 1)
            });
            let d = ulp_diff(gf, wf);
            if d > worst.0 {
                worst = (d, i + 1);
            }
            assert!(
                d <= MAX_GOLDEN_ULP,
                "hdr-curve.golden line {} differs by {d} ULP (> {MAX_GOLDEN_ULP}): got {gf}, want {wf}",
                i + 1
            );
        }
    }
    if worst.0 > 0 {
        eprintln!(
            "hdr-curve golden: max libm ULP drift = {} (line {}), within {MAX_GOLDEN_ULP}",
            worst.0, worst.1
        );
    }
}

/// Spot checks that pin the golden to the spec's formula shape at the
/// documented anchor points (the full 256-point curves are the golden test).
#[test]
fn golden_anchor_points() {
    // PQ EOTF at normalised 0 / 0.5 / 1.0 (1.0 == 10 000 nits).
    assert_eq!(st2084_to_linear_channel(0.0), 0.0);
    assert_eq!(st2084_to_linear_channel(1.0), 1.0);
    let mid = st2084_to_linear_channel(0.5);
    assert!(
        (0.009..0.010).contains(&mid),
        "PQ EOTF(0.5) = {mid} (expect ~0.00923)"
    );
    // HLG OOTF/EOTF anchors: branch point 1/2 -> 1/12, white -> ~1.
    assert_eq!(hlg_to_linear_channel(0.5), 1.0 / 12.0);
    assert!((hlg_to_linear_channel(1.0) - 1.0).abs() < 1e-3);
    assert_eq!(linear_to_hlg_channel(0.0), 0.0);
    assert!((linear_to_hlg_channel(1.0 / 12.0) - 0.5).abs() < 1e-12);
}
