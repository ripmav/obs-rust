# Test matrix: obs-media-io scaler trait (P2-03.1)

- Test file / issue: `crates/obs-media-io/src/scaler.rs` (inline `#[cfg(test)] mod tests`)
- Task: P2-03.1
- Golden files: none — the module is the contract only (trait + status +
  documented creation shape); the swscale output goldens land with
  P2-03.2/.4.

Spec: S-044 §3.1 (status codes), §5.4 R34/R35 (creation shape), §9 (the
scaler is an injected dependency). Crate: `crates/obs-media-io`, module
`scaler`. Reference: `libobs/media-io/video-scaler.h` +
`video-scaler-ffmpeg.c` (pinned 33.0.1, read-only).

| Case                               | Input                                                                                 | Expected                                                                                                                 | Platforms             | Status |
| ---------------------------------- | ------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ | --------------------- | ------ |
| `status_codes_match_c`             | `ScalerStatus::{Success, BadConversion, Failed}` as `i32`, and `i32::from` round-trip | 0, -1, -2 (C `VIDEO_SCALER_SUCCESS`/`_BAD_CONVERSION`/`_FAILED`, S-044 §3.1)                                             | Linux, Windows, macOS | pass   |
| `trait_is_object_safe_with_a_fake` | a logging fake behind `Box<dyn Scaler>` scales an initialised YUY2 4x2 frame          | the trait is object-safe; `scale` writes the fake's first row (0xAB × linesize) into `dst` plane 0 and returns `Success` | Linux, Windows, macOS | pass   |

Notes:

- The creation-argument shape `(dst = &VideoScaleInfo, src = &VideoScaleInfo, flags = VideoScaleType)`, the C flag mapping
  (`get_ffmpeg_scale_type`: DEFAULT → SWS_FAST_BILINEAR, POINT → SWS_POINT,
  FAST_BILINEAR → SWS_FAST_BILINEAR, BILINEAR → SWS_BILINEAR|SWS_AREA,
  BICUBIC → SWS_BICUBIC, out of range → SWS_POINT) and the R34 "scaler
  needed" predicate are **documented** on the module (the Done-when of
  P2-03.1), not tested — there is no implementation yet (P2-03.2 is
  deferred: libswscale is not available on this host or in CI).
- The subtask text's "(default `SWS_BICUBIC`)" matches the pre-30 OBS
  scaler; the pinned 33.0.1 reference maps `VIDEO_SCALE_DEFAULT` →
  `SWS_FAST_BILINEAR` (documented in the module; P2-03.2 copies the pinned
  C exactly).
