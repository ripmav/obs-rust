//! `hdr` — HDR transfer-function reference maths (P2-05.1/.2/.3, S-053 R40/R41).
//!
//! libobs has **no CPU-side PQ/HLG maths**: the SMPTE ST 2084 (PQ) and
//! BT.2100 HLG curves live in the built-in shader library
//! `libobs/data/color.effect` (spec S-053 §5.4 R40/R41), compiled per
//! graphics back-end. This module is therefore a **pure-Rust reference
//! implementation**, not a C port: the constants below are transcribed
//! verbatim from the pinned checkout
//! (`/home/ripmav/projects/obs-studio/libobs/data/color.effect`, tag
//! 33.0.1) and the formulas follow the shader functions exactly, in `f64`
//! (the shaders evaluate in `f32`; `f64` is the reference precision here).
//!
//! The 256-point curve golden is `test/golden/hdr-curve.golden`, generated
//! from these formulas and byte-compared by
//! `tests/hdr_curve.rs` (P2-05.3).
//!
//! ## Ranges and conventions (matching the shaders)
//!
//! - [`st2084_to_linear_channel`] returns **normalised** linear light in
//!   `0..1` where `1.0` is 10 000 nits — the shader's `st2084_to_linear`
//!   omits the standard EOTF's `* 10000` factor (nit scaling happens in the
//!   `format_conversion.effect` callers via `hdr_lw`/`hdr_lmax`).
//! - [`linear_to_hlg_channel`] is the faithful BT.2100 OETF: it is
//!   **continuous at the `u = 1/12` branch point** (the `sqrt(3u)` and log
//!   branches meet to ~5e-10, because the pinned `alpha` is exactly the
//!   value that makes them join: `alpha = 1 − e^((0.5−gamma)/beta)`), it is
//!   **monotonic on `0..1`**, and `OETF(1) ≈ 1` (to ~5e-9). The shader
//!   callers saturate the output texture, but the channel function itself
//!   stays within `0..1` for `u` in `0..1`.
//! - [`hlg_apply_ootf`] is the BT.2100 OOTF system-gamma step
//!   (`rgb * Y^gamma`, `Y` from the Rec.2020 luma weights); the shaders use
//!   `gamma = -1/6` inside `linear_to_hlg` and a filter-supplied exponent
//!   (`hdr_lmax`-derived) inside `hlg_to_linear`.
//!
//! ## Tonemap constants (P2-05.2)
//!
//! The `sdr-on-hdr` / `hdr-tonemap` filters (Phase 5, P5-01.4,
//! `hdr_tonemap_filter.effect` / `sdr_on_hdr_filter.effect`) build their
//! pipelines from the `color.effect` library (S-053 R40) plus the sRGB curve
//! of `libobs/graphics/srgb.h` (ported in `obs-math::srgb`, P1-18). The
//! constants they pin, transcribed from the pinned `color.effect`:
//!
//! | Constant set        | Values (f64 literals as written in the shader)                                                                                                                                      |
//! | ------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
//! | ST 2084 PQ          | `m1 = 0.1593017578`, `m2 = 78.84375`, `c1 = 0.8359375`, `c2 = 18.8515625`, `c3 = 18.6875` (OETF: `((c1 + c2·xᵐ¹)/(1 + c3·xᵐ¹))ᵐ²`; EOTF: `((max(c−c1,0))/(c2 − c3·c))^(1/m1)`, `c = u^(1/m2)`) |
//! | HLG (BT.2100)       | `alpha = 0.28466892`, `beta = 0.17883277`, `gamma = 0.55991073` (OETF: `u ≤ 1/12 ? √(3u) : log2(12u − alpha)·(beta·ln2) + gamma`; EOTF: `u ≤ 1/2 ? u²/3 : (exp2(u·ln2/beta − ln2·gamma/beta) + alpha)/12`) |
//! | HLG OOTF luma       | `Y = 0.2627·R + 0.678·G + 0.0593·B` (weights sum to 1)                                                                                                                               |
//! | sRGB curve (srgb.h) | decode: `u ≤ 0.04045 ? u/12.92 : ((u+0.055)/1.055)^2.4`; encode: `u ≤ 0.0031308 ? 12.92u : 1.055·u^(1/2.4) − 0.055` (`obs-math::srgb`, S-009 R120/R121)                                |
//! | `reinhard`          | `rgb /= rgb + 1`, saturate to `0..1`, `pow(1/2.4)`, then `srgb_nonlinear_to_linear`                                                                                                   |
//! | `rec709_to_rec2020` | rows `(0.62740389593469903, 0.32928303837788370, 0.043313065687417225)`, `(0.069097289358232075, 0.91954039507545871, 0.011362315566309178)`, `(0.016391438875150280, 0.088013307877225749, 0.89559525324762401)` |
//! | `rec2020_to_rec709` | rows `(1.6604910021084345, −0.58764113878854951, −0.072849863319884883)`, `(−0.12455047452159074, 1.1328998971259603, −0.0083494226043694768)`, `(−0.018150763354905303, −0.10057889800800739, 1.1187296613629127)` |
//!
//! "Tonemap" in the effect technique names = `rec709_to_rec2020`,
//! `reinhard`, `rec2020_to_rec709` (S-053 §5.4 conventions). The
//! matrix/reinhard constants are documented here (and committed in the
//! golden's header) for P5-01.4; the matrices themselves are not re-implemented
//! in this crate (no consumer yet).

/// SMPTE ST 2084 OETF exponent `m1` (shader literal `0.1593017578`).
pub const ST2084_M1: f64 = 0.1593017578;
/// SMPTE ST 2084 EOTF exponent `m2` (shader literal `78.84375`).
pub const ST2084_M2: f64 = 78.84375;
/// SMPTE ST 2084 constant `c1` (shader literal `0.8359375`).
pub const ST2084_C1: f64 = 0.8359375;
/// SMPTE ST 2084 constant `c2` (shader literal `18.8515625`).
pub const ST2084_C2: f64 = 18.8515625;
/// SMPTE ST 2084 constant `c3` (shader literal `18.6875`).
pub const ST2084_C3: f64 = 18.6875;

/// BT.2100 HLG constant `alpha` (shader literal `0.28466892`).
pub const HLG_ALPHA: f64 = 0.28466892;
/// BT.2100 HLG constant `beta` (shader literal `0.17883277`).
pub const HLG_BETA: f64 = 0.17883277;
/// BT.2100 HLG constant `gamma` (shader literal `0.55991073`).
pub const HLG_GAMMA: f64 = 0.55991073;

/// Rec.2020 luma weights of the HLG OOTF (shader literal
/// `float3(0.2627, 0.678, 0.0593)`; they sum to 1).
pub const HLG_LUMA: [f64; 3] = [0.2627, 0.678, 0.0593];

/// SMPTE ST 2084 PQ EOTF (shader `st2084_to_linear_channel`), per channel.
///
/// `c = |u|^(1/m2)`; result `((max(c − c1, 0)) / (c2 − c3·c))^(1/m1)`.
/// Returns **normalised** linear light in `0..1` (`1.0` = 10 000 nits), as
/// the shader does — no `* 10000` nit factor.
#[must_use]
pub fn st2084_to_linear_channel(u: f64) -> f64 {
    let c = u.abs().powf(1.0 / ST2084_M2);
    (((c - ST2084_C1).max(0.0)) / (ST2084_C2 - ST2084_C3 * c))
        .abs()
        .powf(1.0 / ST2084_M1)
}

/// SMPTE ST 2084 PQ OETF (shader `linear_to_st2084_channel`), per channel.
///
/// `c = |x|^m1`; result `((c1 + c2·c) / (1 + c3·c))^m2`. Inverse of
/// [`st2084_to_linear_channel`] on `0..1` up to the constants' rounding.
#[must_use]
pub fn linear_to_st2084_channel(x: f64) -> f64 {
    let c = x.abs().powf(ST2084_M1);
    ((ST2084_C1 + ST2084_C2 * c) / (1.0 + ST2084_C3 * c)).powf(ST2084_M2)
}

/// BT.2100 HLG OETF (shader `linear_to_hlg_channel`), per channel.
///
/// `u ≤ 1/12 ? √(3u) : log2(12u − alpha)·(beta·ln2) + gamma`. The faithful
/// BT.2100 OETF: continuous at the `1/12` branch point (the pinned `alpha`
/// makes the two branches meet), monotonic on `0..1`, and `≈ 1` at `u = 1`
/// (inverse of [`hlg_to_linear_channel`] up to the constants' rounding).
#[must_use]
pub fn linear_to_hlg_channel(u: f64) -> f64 {
    // Mirror the EOTF's transcription: `ln2_i = 1/ln2`, `m = beta / ln2_i`
    // (= beta·ln2), exactly as the shader's `linear_to_hlg_channel` writes
    // it (`float ln2_i = 1./log(2.); float m = 0.17883277 / ln2_i;`).
    let ln2_i = 1.0 / f64::ln(2.0);
    let m = HLG_BETA / ln2_i;
    if u <= 1.0 / 12.0 {
        (3.0 * u).sqrt()
    } else {
        (12.0 * u - HLG_ALPHA).log2() * m + HLG_GAMMA
    }
}

/// BT.2100 HLG EOTF (shader `hlg_to_linear_channel`), per channel.
///
/// `u ≤ 1/2 ? u²/3 : (exp2(u·(ln2/beta) − (ln2·gamma)/beta) + alpha)/12`.
/// Returns relative (scene-light-referred, pre-OOTF) light with
/// `EOTF(1) ≈ 1`.
#[must_use]
pub fn hlg_to_linear_channel(u: f64) -> f64 {
    let ln2_i = 1.0 / f64::ln(2.0);
    let m = ln2_i / HLG_BETA;
    let a = -ln2_i * HLG_GAMMA / HLG_BETA;
    if u <= 0.5 {
        (u * u) / 3.0
    } else {
        ((u * m + a).exp2() + HLG_ALPHA) / 12.0
    }
}

/// Rec.2020 luma of an RGB triple (the HLG OOTF `Y`).
#[must_use]
pub fn hlg_luma(rgb: [f64; 3]) -> f64 {
    rgb[0] * HLG_LUMA[0] + rgb[1] * HLG_LUMA[1] + rgb[2] * HLG_LUMA[2]
}

/// BT.2100 OOTF system-gamma step (the `rgb *= pow(Ys, exponent)` of shader
/// `hlg_to_linear`): `rgb * luma(rgb)^gamma`. Mirrors `hlg_to_linear`
/// faithfully — **no** luma clamp: the `6.10352e-5` guard belongs to the
/// *encode* side (`linear_to_hlg`'s `Yd` and `maxRGB_eetf_internal`), not to
/// the decode-side OOTF here.
#[must_use]
pub fn hlg_apply_ootf(rgb: [f64; 3], gamma: f64) -> [f64; 3] {
    let s = hlg_luma(rgb).powf(gamma);
    [rgb[0] * s, rgb[1] * s, rgb[2] * s]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The constants must equal the literals pinned in the shader
    /// (`libobs/data/color.effect`, S-053 R40/R41) — compare against the
    /// literals re-typed here so a "helpful" constant edit fails.
    #[test]
    fn constants_match_color_effect() {
        assert_eq!(ST2084_M1, 0.1593017578f64);
        assert_eq!(ST2084_M2, 78.84375f64);
        assert_eq!(ST2084_C1, 0.8359375f64);
        assert_eq!(ST2084_C2, 18.8515625f64);
        assert_eq!(ST2084_C3, 18.6875f64);
        assert_eq!(HLG_ALPHA, 0.28466892f64);
        assert_eq!(HLG_BETA, 0.17883277f64);
        assert_eq!(HLG_GAMMA, 0.55991073f64);
        assert_eq!(HLG_LUMA, [0.2627f64, 0.678, 0.0593]);
    }

    /// PQ EOTF anchors (normalised scale, `1.0` = 10 000 nits):
    /// `EOTF(0) = 0`, `EOTF(1) = 1` exactly (the constants make the ratio
    /// exactly 1 there), `EOTF(0.5) ≈ 0.00923` (≈ 92 nits).
    #[test]
    fn st2084_anchors() {
        assert_eq!(st2084_to_linear_channel(0.0), 0.0);
        assert_eq!(st2084_to_linear_channel(1.0), 1.0);
        let mid = st2084_to_linear_channel(0.5);
        assert!((0.009..0.010).contains(&mid), "EOTF(0.5) = {mid}");
        // OETF(0) is NOT 0: `((c1 + 0)/(1 + 0))^m2 = c1^m2 ≈ 7.31e-7` (the
        // shader behaves identically). OETF(1) lands just around 1:
        let o0 = linear_to_st2084_channel(0.0);
        assert!(
            (o0 - ST2084_C1.powf(ST2084_M2)).abs() < 1e-15 && o0 < 1e-6,
            "OETF(0) = {o0}"
        );
        assert!((linear_to_st2084_channel(1.0) - 1.0).abs() < 1e-6);
    }

    /// PQ round-trip on the golden sample grid: `EOTF(OETF(u)) ≈ u`.
    #[test]
    fn st2084_roundtrip() {
        for i in 0..=256u32 {
            let u = f64::from(i) / 256.0;
            let rt = st2084_to_linear_channel(linear_to_st2084_channel(u));
            assert!(
                (rt - u).abs() < 1e-9,
                "roundtrip at {u}: {rt} (err {})",
                (rt - u).abs()
            );
        }
    }

    /// HLG round-trip on the golden sample grid: `EOTF(OETF(u)) ≈ u`. Unlike
    /// the PQ round-trip — which is algebraically inverse for ANY constants
    /// and so is blind to a slope slip — this pins the OETF's log-branch
    /// slope: a wrong `m` (e.g. `beta/ln2` instead of `beta·ln2`) breaks it.
    #[test]
    fn hlg_roundtrip() {
        for i in 0..=255u32 {
            let u = f64::from(i) / 255.0;
            let rt = hlg_to_linear_channel(linear_to_hlg_channel(u));
            assert!(
                (rt - u).abs() < 1e-9,
                "roundtrip at {u}: {rt} (err {})",
                (rt - u).abs()
            );
        }
    }

    /// HLG anchors: `EOTF(0) = 0`, the `1/2` branch point gives `1/12`,
    /// `EOTF(1) ≈ 1` (constants rounding), `OETF(0) = 0`, `OETF(1/12) = 1/2`
    /// with the log branch **continuous** there (the faithful OETF meets the
    /// `sqrt` branch's `0.5`), and `OETF(1) ≈ 1` (inverse of the EOTF).
    #[test]
    fn hlg_anchors() {
        assert_eq!(hlg_to_linear_channel(0.0), 0.0);
        assert_eq!(hlg_to_linear_channel(0.5), 1.0 / 12.0);
        assert!((hlg_to_linear_channel(1.0) - 1.0).abs() < 1e-3);
        assert_eq!(linear_to_hlg_channel(0.0), 0.0);
        assert!((linear_to_hlg_channel(1.0 / 12.0) - 0.5).abs() < 1e-12);
        // ... and the log branch is continuous with it just above the break
        // (the pinned alpha makes the two branches meet), not a drop back.
        assert!((linear_to_hlg_channel(1.0 / 12.0 + 1e-9) - 0.5).abs() < 1e-6);
        assert!((linear_to_hlg_channel(1.0) - 1.0).abs() < 1e-5);
        // OOTF: white (luma 1) is a fixed point for any gamma.
        let white = [1.0f64, 1.0, 1.0];
        let out = hlg_apply_ootf(white, 1.2789);
        assert!((out[0] - 1.0).abs() < 1e-12);
        assert!((hlg_luma(white) - 1.0).abs() < 1e-12);
        // gamma = 0 is the identity.
        let out = hlg_apply_ootf([0.3, 0.4, 0.2], 0.0);
        assert_eq!(out, [0.3, 0.4, 0.2]);
    }

    /// Monotonicity of all four curves (PQ both ways, HLG EOTF, HLG OETF) on
    /// `0..1`. The faithful HLG OETF is monotonic too — its `1/12` branch
    /// point is continuous (see the module doc), so there is no drop to
    /// exclude.
    #[test]
    fn curves_monotonic() {
        let curves: [&dyn Fn(f64) -> f64; 4] = [
            &st2084_to_linear_channel,
            &linear_to_st2084_channel,
            &hlg_to_linear_channel,
            &linear_to_hlg_channel,
        ];
        for f in curves {
            let mut prev = f(0.0);
            let mut i = 1;
            while i <= 256 {
                let u = i as f64 / 256.0;
                let v = f(u);
                assert!(v >= prev, "curve not monotonic at {u}");
                prev = v;
                i += 1;
            }
        }
    }
}
