# Test matrix: obs-media-io HDR transfer functions (P2-05.1/.2/.3)

- Test file: `crates/obs-media-io/tests/hdr_curve.rs`
- Task: P2-05.1 (transfer functions), P2-05.2 (tonemap constants),
  P2-05.3 (golden)
- Golden files: `test/golden/hdr-curve.golden` (PQ/HLG 256-point curves +
  the tonemap-constant table header; generated from the Rust formulas —
  libobs has no CPU-side PQ/HLG maths, the reference lives in the shader
  library `libobs/data/color.effect`, spec S-053 R40/R41)

Spec: S-053 §5.4 R40/R41 (the shader-side PQ/HLG constants the curves must
agree with). Crate: `crates/obs-media-io`, module `hdr`
(`src/hdr.rs`, inline `#[cfg(test)] mod tests` — out of the mechanical
scope of `tools/test-matrix-check.py`, listed for completeness).

| Area                                              | Pinned by test                                  | Notes                                                                                                                                                                                                                                                                                                          | Platforms             | Status |
| ------------------------------------------------- | ----------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| constants = the `color.effect` literals           | `hdr` unit `constants_match_color_effect`       | `m1/m2/c1/c2/c3 = 0.1593017578 / 78.84375 / 0.8359375 / 18.8515625 / 18.6875`; HLG `alpha/beta/gamma = 0.28466892 / 0.17883277 / 0.55991073`; luma weights `0.2627/0.678/0.0593` — re-typed literals so a constant "improvement" fails.                                                                        | Linux, Windows, macOS | pass   |
| PQ anchors + round-trip                           | `hdr` unit `st2084_anchors`, `st2084_roundtrip` | EOTF(0) = 0, EOTF(1) = 1 exactly, EOTF(0.5) ≈ 0.00923 (normalised scale, 1.0 = 10 000 nits — the shader omits the `* 10000`); OETF(0) = c1^m2 ≈ 7.3e-7 (not 0); `EOTF(OETF(u)) ≈ u` on the 1/256 grid (1e-9).                                                                                                  | Linux, Windows, macOS | pass   |
| HLG anchors + OOTF                                | `hdr` unit `hlg_anchors`                        | EOTF branch point `0.5 → 1/12`, EOTF(1) ≈ 1 (constants rounding, < 1e-3), OETF(0) = 0, OETF(1/12) = 1/2 with the branch drop just above (OETF not monotonic — quirk), OETF(1) > 1 (shader callers saturate — quirk); OOTF white fixed point, `gamma = 0` identity.                                             | Linux, Windows, macOS | pass   |
| monotonicity                                      | `hdr` unit `curves_monotonic`                   | PQ both ways + HLG EOTF non-decreasing on `0..1` (256 samples); HLG OETF excluded — pinned branch discontinuity at `u = 1/12` (asserted in `hlg_anchors`): `sqrt` branch hits 0.5, log branch just above ≈ 0.4353, same in the shader.                                                                         | Linux, Windows, macOS | pass   |
| **256-point curve golden (byte-identical regen)** | `hdr_curve_golden_is_byte_identical`            | four sections × 256 values at `u = i/255` (`i = 0..=255`), `f64`, `{:.17}`; regenerate + compare in-test (`HDR_GOLDEN_REGEN=1`); the header carries the pinned constants + the P2-05.2 tonemap-constant table (sRGB curve from `graphics/srgb.h`, `reinhard`, `rec709_to_rec2020` / `rec2020_to_rec709` rows). | Linux, Windows, macOS | pass   |
| golden anchor spot checks                         | `hdr_curve_golden_anchor_points`                | the PQ 0/0.5/1.0 and HLG 1/2 + 1/12 anchors re-asserted against the golden test binary.                                                                                                                                                                                                                        | Linux, Windows, macOS | pass   |

Notes: pure-Rust reference implementation (f64), not a C port — the shader
evaluates the same formulas in f32; the tonemap matrices/`reinhard` are
documented (module doc + golden header) for the Phase-5 filters (P5-01.4)
but not re-implemented in this crate (no consumer yet).
