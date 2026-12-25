//! The video scaler contract (P2-03.1): the [`Scaler`] trait, the status
//! codes and the creation-argument shape of C `video_scaler_*`.
//!
//! Reference (read-only pin, OBS 33.0.1): `libobs/media-io/video-scaler.h`
//! — the contract (`video_scaler_t`, `VIDEO_SCALER_SUCCESS`/`_BAD_CONVERSION`/
//! `_FAILED`, `video_scaler_create`/`_destroy`/`_scale`) — and the swscale-
//! backed implementation `video-scaler-ffmpeg.c`. Spec S-044 §5.4 R34/R35
//! (when a scaler is needed and how it is created); S-013-R57 (the FFmpeg
//! mapping — landed with the implementation, P2-03.2).
//!
//! This module is the pure-Rust contract only (trait + status +
//! documented creation shape). The swscale-backed implementation landed
//! with P2-03.2 as [`scaler_ffmpeg`](crate::scaler_ffmpeg) — **feature-
//! gated** (Cargo feature `swscale`; raw FFI to the system libswscale/
//! libavutil per ADR 0005 rule 5, off by default so this core crate stays
//! portable) — and the 8-conversion hash goldens vs the C are P2-03.4
//! (their FFmpeg-version/CI-alignment decision).
//!
//! ## Creation (S-044 R35; C `video_scaler_create`)
//!
//! A scaler is created with **`(dst, src, flags)`**:
//!
//! - `dst: &[`crate::enums::VideoScaleInfo`]` — the destination geometry
//!   (`format`, `width`, `height`, `range`, `colorspace`),
//! - `src: &[`crate::enums::VideoScaleInfo`]` — the source geometry (same shape),
//! - `flags: `[`crate::enums::VideoScaleType`]` — the scale type (C `enum video_scale_type`).
//!
//! The factory has the shape
//! `video_scaler_create(dst: &VideoScaleInfo, src: &VideoScaleInfo, flags:
//! VideoScaleType) -> Result<Box<dyn Scaler>, ScalerStatus>` — a `Scaler`
//! is a trait object (S-044 §9: the scaler is an *injected dependency*; the
//! avio vectors drive the trait with logging fakes whose creation arguments
//! are part of the expectations). [`scaler_ffmpeg::video_scaler_create`]
//! (P2-03.2, feature `swscale`) is that factory; its [`scaler_ffmpeg::factory`]
//! wraps it for the [`ScalerFactory`](crate::video_output::ScalerFactory)
//! seam.
//!
//! The caller (video-io, S-044 R35) creates the scaler with
//! `(dst = conv, src = {out.format, out.width, out.height, out.range,
//! out.colorspace}, FAST_BILINEAR)` and allocates three conversion buffers
//! for `(conv.format, conv.width, conv.height)` (S-013
//! [`video_frame_init`](crate::frame::video_frame_init));
//! [`ScalerStatus::BadConversion`] → ERROR `video_input_init: Bad scale
//! conversion type`, any other non-success → ERROR `video_input_init: Failed
//! to create scaler`; either way the connect fails and nothing changes
//! (S-044 R35/R36).
//!
//! ### The flag set (C `get_ffmpeg_scale_type`, video-scaler-ffmpeg.c)
//!
//! The P2-03.2 implementation copies the C mapping **exactly** (the
//! output bytes depend on it — do not "improve" it) —
//! [`scaler_ffmpeg`](crate::scaler_ffmpeg) does:
//!
//! | `VideoScaleType`     | swscale flags (C)        |
//! | -------------------- | ------------------------ |
//! | `Default`            | `SWS_FAST_BILINEAR`      |
//! | `Point`              | `SWS_POINT`              |
//! | `FastBilinear`       | `SWS_FAST_BILINEAR`      |
//! | `Bilinear`           | `SWS_BILINEAR \| SWS_AREA` |
//! | `Bicubic`            | `SWS_BICUBIC`            |
//! | out of range         | `SWS_POINT` (C's trailing `return`) |
//!
//! Note: the P2-03 subtask text carries a "(default `SWS_BICUBIC`)"
//! parenthetical — that matches the **pre-30** OBS scaler, which hard-coded
//! `SWS_BICUBIC` in its `sws_getContext` call. The pinned 33.0.1 reference
//! (the normative source for this port) maps `VIDEO_SCALE_DEFAULT` →
//! `SWS_FAST_BILINEAR` as tabulated above, and S-044 R35's video-io wiring
//! passes `FAST_BILINEAR` explicitly. P2-03.2 replicates the pinned C.
//!
//! The other mappings the factory must copy (P2-03.2, S-013-R57):
//! `get_ffmpeg_video_format` (obs format → `AVPixelFormat`; `NONE`/`AYUV`/
//! `V210`/`R10L` and every value the C switch's `default` arm catches → `AV_PIX_FMT_NONE` → [`ScalerStatus::BadConversion`], the Q-10
//! "Bad scale conversion type" rejection), `get_ffmpeg_coeffs` (colour
//! space → sws coefficients: DEFAULT/709/SRGB → ITU709, 601 → ITU601,
//! 2100_PQ/2100_HLG → BT2020) and `get_ffmpeg_range_type` (DEFAULT/PARTIAL
//! → 0, FULL → 1).
//!
//! ## When a scaler is needed (S-044 R34)
//!
//! A scaler is needed iff any of `conv.width != out.width`,
//! `conv.height != out.height`, `conv.format != out.format`,
//! `!match_range`, `!match_space` holds, with
//! `match_range(a, b) = ((a == FULL) == (b == FULL))` and
//! `match_space(a, b) = a == DEFAULT || b == DEFAULT || collapse(a) ==
//! collapse(b)` (`collapse(SRGB) = 709`, `collapse(2100_HLG) = 2100_PQ`,
//! others identity). The predicate itself belongs to the video-io port
//! (P2-09.2); this module only carries the contract.

use crate::frame::VideoFrame;

impl From<ScalerStatus> for i32 {
    /// The C integer a scaler call/create returns (the FFI wrapper's form).
    fn from(status: ScalerStatus) -> i32 {
        status as i32
    }
}

/// C scaler status codes (`video-scaler.h`; S-044 §3.1):
/// `VIDEO_SCALER_SUCCESS = 0`, `VIDEO_SCALER_BAD_CONVERSION = -1`,
/// `VIDEO_SCALER_FAILED = -2`.
///
/// `Success` is the only code a [`Scaler::scale`] returns for a completed
/// conversion (C `video_scaler_scale` signals failure as `false` + an ERROR
/// log); `BadConversion`/`Failed` are the creation-time codes of C
/// `video_scaler_create` (see the module docs — the `scaler_ffmpeg` factory maps
/// them onto the creation `Result`).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScalerStatus {
    /// C `VIDEO_SCALER_SUCCESS` (0) — the operation succeeded.
    Success = 0,
    /// C `VIDEO_SCALER_BAD_CONVERSION` (-1) — the requested conversion is
    /// not supported. C `video_scaler_create`: a src/dst pixel format with
    /// no `AVPixelFormat` mapping (`get_ffmpeg_video_format` →
    /// `AV_PIX_FMT_NONE` — `NONE`, `AYUV` and every unknown value; S-044
    /// Q-10: a `NONE`-format conversion reaches the scaler and is rejected
    /// here, ERROR `video_input_init: Bad scale conversion type`).
    BadConversion = -1,
    /// C `VIDEO_SCALER_FAILED` (-2) — any other failure. C
    /// `video_scaler_create`: NULL out-param, allocation or swscale context
    /// failure (ERROR `video_input_init: Failed to create scaler`).
    Failed = -2,
}

/// The video scaler contract (C `struct video_scaler` / `video_scaler_t`):
/// converts one frame's planes into another's, rescaling format, size,
/// range and colour space as configured at creation.
///
/// Object-safe by design — the conformance vectors (S-044 avio) drive the
/// trait with logging fakes; the `scaler_ffmpeg` swscale implementation
/// (P2-03.2, feature-gated) is one implementation behind `Box<dyn Scaler>`.
///
/// # Threading
///
/// C calls `video_scaler_scale` on the video worker thread while the input
/// lock is held (S-044 R39); the trait inherits that contract — one
/// [`Scaler`] is used by one consumer at a time.
pub trait Scaler {
    /// C `video_scaler_scale(scaler, output[], out_linesize[], input[],
    /// in_linesize[])`: scales the `src` frame's planes into the `dst`
    /// frame's planes.
    ///
    /// `dst`'s planes must already be allocated for the destination
    /// geometry (the video-io conversion buffers, S-044 R35: three buffers
    /// allocated with S-013 [`video_frame_init`](crate::frame::video_frame_init)
    /// for `(conv.format, conv.width, conv.height)`); the implementation writes
    /// `dst.linesize[i]`-strided rows of `dst.data[i]` and leaves the rest
    /// of `dst` untouched (C `video_scaler_scale` copies its internal
    /// `av_image_alloc` buffers into the caller's `output[]`/
    /// `out_linesize[]` plane by plane, min-linesize row-wise when they
    /// differ).
    ///
    /// Returns [`ScalerStatus::Success`] on a completed conversion. Any
    /// other status is a failure the caller handles per S-044 R21: log
    /// WARNING `video-io: Could not scale frame!` and skip this input's
    /// callback for the frame (the conversion-buffer index advances
    /// regardless). The C `bool` return maps to `Success`/`Failed` (the C
    /// `scale` never returns `BadConversion` — that is a creation-time
    /// code).
    fn scale(&mut self, dst: &mut VideoFrame, src: &VideoFrame) -> ScalerStatus;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The status codes are the C numbers (S-044 §3.1 / video-scaler.h).
    #[test]
    fn status_codes_match_c() {
        assert_eq!(ScalerStatus::Success as i32, 0);
        assert_eq!(ScalerStatus::BadConversion as i32, -1);
        assert_eq!(ScalerStatus::Failed as i32, -2);
        // Round-trip through the C integers the FFI wrapper will use.
        for (i32_value, variant) in [
            (0, ScalerStatus::Success),
            (-1, ScalerStatus::BadConversion),
            (-2, ScalerStatus::Failed),
        ] {
            assert_eq!(i32::from(variant), i32_value);
        }
    }

    /// The trait is object-safe and usable as the injected dependency the
    /// avio vectors describe: a logging fake behind `Box<dyn Scaler>` whose
    /// scale call is observable and whose status the caller sees.
    #[test]
    fn trait_is_object_safe_with_a_fake() {
        struct LoggingFake;
        impl Scaler for LoggingFake {
            fn scale(&mut self, dst: &mut VideoFrame, _src: &VideoFrame) -> ScalerStatus {
                // The fake "converts": plane 0's first row becomes 0xAB.
                if !dst.data[0].is_null() {
                    // SAFETY: the test frame below is initialised for YUY2
                    // 4x2 — plane 0 is one block of linesize[0] * 2 rows;
                    // writing the first row (linesize[0] bytes) is within it.
                    unsafe {
                        std::slice::from_raw_parts_mut(dst.data[0], dst.linesize[0] as usize)
                            .fill(0xAB);
                    }
                }
                ScalerStatus::Success
            }
        }

        let mut scaler: Box<dyn Scaler> = Box::new(LoggingFake);
        let mut dst = VideoFrame::default();
        let src = VideoFrame::default();
        crate::frame::video_frame_init(&mut dst, 4, 4, 2).expect("YUY2 4x2 allocates");
        assert_eq!(scaler.scale(&mut dst, &src), ScalerStatus::Success);
        // Plane 0 of a YUY2 4x2 frame: linesize 8, two rows — the fake wrote
        // the first row's 8 bytes.
        // SAFETY: dst plane 0 covers linesize[0] bytes for one row (2 rows
        // allocated); reading them back is within the allocation.
        let row = unsafe { std::slice::from_raw_parts(dst.data[0], dst.linesize[0] as usize) };
        assert_eq!(row, &[0xAB; 8]);
        crate::frame::video_frame_free(&mut dst);
    }
}
