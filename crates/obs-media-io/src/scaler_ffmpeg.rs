//! The swscale-backed video scaler (P2-03.2): the [`Scaler`] trait seam
//! (P2-03.1) implemented on C `video_scaler_create` / `_scale` from
//! `libobs/media-io/video-scaler-ffmpeg.c` (270 lines, pinned OBS 33.0.1,
//! read-only) — raw FFI to `libswscale` + `libavutil`, no `swscale`/`ffmpeg`
//! crate (ADR 0005 rule 5).
//!
//! **Feature-gated** (Cargo feature `swscale`): this module — and the
//! build.rs link to the system FFmpeg libraries — only exist with the
//! feature on, because obs-media-io is a core crate that must build on
//! machines (and CI jobs) without libswscale. With the feature on,
//! `libswscale-dev`/`libavutil-dev` are required (build.rs hard-fails with
//! the install hint otherwise — the pulse crate's pattern).
//!
//! Spec: S-044 §3.1 (status codes), §5.4 R34/R35 (creation args + error
//! paths), Q-10 (a `NONE`-format conversion is rejected here —
//! `Bad scale conversion type`). Reference: `video-scaler.h` (the contract —
//! [`Scaler`](crate::scaler::Scaler) + [`ScalerStatus`] mirror it) and
//! `video-scaler-ffmpeg.c` (the implementation ported below).
//!
//! ## What is copied verbatim (the subtask's pitfall)
//!
//! The output bytes depend on the exact flags/colour setup, so the four C
//! mapping functions are transcribed **exactly** — including the cases that
//! look surprising (do NOT "improve" them):
//!
//! - [`get_ffmpeg_scale_type`] — `VIDEO_SCALE_DEFAULT` → `SWS_FAST_BILINEAR`
//!   (the pinned 33.0.1 mapping; the subtask text's "(default `SWS_BICUBIC`)"
//!   parenthetical matched the **pre-30** scaler), `POINT` → `SWS_POINT`,
//!   `FAST_BILINEAR` → `SWS_FAST_BILINEAR`, `BILINEAR` →
//!   `SWS_BILINEAR | SWS_AREA`, `BICUBIC` → `SWS_BICUBIC`. C's trailing
//!   `return SWS_POINT` (an out-of-enum integer) is unreachable from the
//!   typed [`VideoScaleType`] — the Rust `match` is exhaustive.
//! - [`get_ffmpeg_coeffs`] — DEFAULT/709/SRGB → `SWS_CS_ITU709`, 601 →
//!   `SWS_CS_ITU601`, 2100_PQ/2100_HLG → `SWS_CS_BT2020` (via
//!   `sws_getCoefficients`).
//! - [`get_ffmpeg_range_type`] — DEFAULT/PARTIAL → 0, FULL → 1.
//! - [`get_ffmpeg_video_format`] — the OBS format → `AVPixelFormat` table
//!   (`BGRX` → `AV_PIX_FMT_BGRA` as in C; `NONE`/`AYUV`/`V210`/`R10L` →
//!   `AV_PIX_FMT_NONE` — C's explicit `NONE`/`AYUV` cases plus its `default`
//!   arm, which the typed enum makes explicit).
//!
//! The creation sequence, the option names/values (`sws_flags`, `srcw`,
//! `srch`, `dstw`, `dsth`, `src_format`, `dst_format`, `src_range`,
//! `dst_range` — the `av_opt_set_int` path the pinned C uses; the subtask
//! text's `sws_getContext` names the pre-30 call shape, and `sws_getContext`
//! is only a convenience wrapper over exactly this alloc/options/init
//! sequence), `sws_setColorspaceDetails(…, 0, FIXED_1_0, FIXED_1_0)`, the
//! `src_height` capture, the `av_image_alloc` internal buffers + the
//! plane-wise min-linesize copy of [`Scaler::scale`], and every `blog` line
//! are reproduced statement for statement.
//!
//! ## Deviations from the C (all documented, none output-affecting)
//!
//! - **Log seam:** C calls `blog(…)` directly; the port emits the same
//!   lines through the crate's injected [`LogSink`] seam (`None` = dropped,
//!   the crate-wide convention). C's `LOG_DEBUG` line
//!   (`sws_setColorspaceDetails failed, ignoring`) has no level in the
//!   delivered three-level [`LogLevel`] — it is emitted at `Info`
//!   (the only level mismatch; the failure itself is ignored exactly as C
//!   does).
//! - **No-UB hardening (the D-1 spirit — the port must not crash where C
//!   has UB):** `av_pix_fmt_desc_get` returning NULL (C would deref it),
//!   `has_plane[comp[i].plane]` indexed outside 0..4 (C's array OOB), and
//!   a NULL caller output plane with a non-NULL internal plane (C's
//!   `memcpy` into NULL) become [`ScalerStatus::Failed`] / a skipped index
//!   instead. All three are unreachable for well-formed input (the
//!   `NONE`/unknown formats never reach the descriptor; FFmpeg descriptors
//!   only carry planes 0..=3; the trait contract pairs `dst` with the
//!   scaler's dst geometry).
//! - **`sws_freeContext` NULL guard:** C's fail path can reach
//!   `video_scaler_destroy` with a NULL context (after an
//!   `av_image_alloc` failure); the port's [`Drop`] guards the call
//!   explicitly instead of relying on libswscale tolerating NULL.
//!
//! ## Verification (host, FFmpeg 7.1.5)
//!
//! The Done-when ("output hash for 8 conversions equals C") was verified on
//! the dev host against the pinned C itself: `test/scaler-ref/` builds
//! `video-scaler-ffmpeg.c` into a dumper harness and `conversions.golden`
//! holds the C's FNV-1a 64 output hashes for the 8 conversions; the replay
//! is automated in `tests/scaler_golden.rs` (P2-03.4) — behind an exact
//! FFmpeg-version-match gate against the golden's provenance header (loud
//! skip on a mismatch, so CI links any FFmpeg) — and shared with the
//! `scaler_ref_compare` example (`cargo run -p obs-media-io --features
//! swscale --example scaler_ref_compare`, the manual regen-diff workflow).
//! The goldens are FFmpeg-version-specific (host 7.1.5 vs the conformance
//! CI's FFmpeg 8) — the version/CI alignment decision is recorded in
//! P2-03.4 (`docs/tests/media-scaler-golden.md`).
//!
//! # Threading
//!
//! [`VideoScaler`] owns the C context and the internal buffers; the
//! [`factory`] hands it out behind the same `Arc<Mutex<…>>` sharing the
//! [`ScalerFactory`](crate::video_output::ScalerFactory) seam requires
//! (C: one consumer at a time on the video worker thread, S-044 R39 — the
//! `Send` assertion below rests on that exclusive access).

use std::ffi::{c_char, c_int, c_void};
use std::ptr;
use std::sync::{Arc, Mutex};

use crate::enums::{VideoColorspace, VideoFormat, VideoRangeType, VideoScaleInfo, VideoScaleType};
use crate::frame::VideoFrame;
use crate::scaler::{Scaler, ScalerStatus};
use crate::video_output::{LogLevel, LogSink};

// ------------------------------------------------------------------- FFI
//
// Raw declarations for the libswscale/libavutil surface the C reference
// uses (ADR 0005: hand-written FFI, no `-sys` crate). The link flags come
// from build.rs (pkg-config libswscale libavutil, feature-gated) — the
// pulse crate's pattern rather than an `#[link]` attribute, because the
// search paths must come from pkg-config (ADR 0005 rule 5; the wasapi
// `#[link(name = "ole32")]` precedent covers Windows system libraries that
// pkg-config cannot resolve).

/// C `struct SwsContext` (opaque — the handle is never dereferenced in
/// Rust, only passed back to libswscale).
#[repr(C)]
struct SwsContext {
    _unused: [u8; 0],
}

/// C `struct SwsFilter` (opaque; the C reference always passes NULL).
#[repr(C)]
struct SwsFilter {
    _unused: [u8; 0],
}

/// C `AVComponentDescriptor` (libavutil/pixdesc.h) — the five `int` fields
/// whose `plane` member the C scaler reads (layout asserted against the
/// FFmpeg 7.1.5 header: size 20, `plane` at 0).
#[repr(C)]
struct AVComponentDescriptor {
    plane: c_int,
    step: c_int,
    offset: c_int,
    shift: c_int,
    depth: c_int,
}

/// C `AVPixFmtDescriptor` (libavutil/pixdesc.h) — the C scaler reads
/// `comp[i].plane` and `log2_chroma_h` from it. Layout asserted against the
/// FFmpeg 7.1.5 header (size 112; `name` 0, `nb_components` 8,
/// `log2_chroma_h` 10, `flags` 16, `comp` 24, `alias` 104); the
/// `ffmpeg_descriptor_mirror_matches_the_ffmpeg_header` test re-checks the
/// offsets at runtime (a wrong mirror reads a garbage `name`).
#[repr(C)]
struct AVPixFmtDescriptor {
    name: *const c_char,
    nb_components: u8,
    log2_chroma_w: u8,
    log2_chroma_h: u8,
    // Padding to the 8-aligned `flags` (header: three `uint8_t` then
    // `uint64_t flags`).
    _pad: [u8; 5],
    flags: u64,
    comp: [AVComponentDescriptor; 4],
    alias: *const c_char,
}

// LP64 layout assertions (FFmpeg 7.1.5 headers, `offsetof` probe).
const _: () = {
    assert!(std::mem::size_of::<AVComponentDescriptor>() == 20);
    assert!(std::mem::size_of::<AVPixFmtDescriptor>() == 112);
    assert!(std::mem::offset_of!(AVPixFmtDescriptor, log2_chroma_h) == 10);
    assert!(std::mem::offset_of!(AVPixFmtDescriptor, flags) == 16);
    assert!(std::mem::offset_of!(AVPixFmtDescriptor, comp) == 24);
    assert!(std::mem::offset_of!(AVPixFmtDescriptor, alias) == 104);
};

unsafe extern "C" {
    // --- libswscale (swscale.h) ---
    fn sws_alloc_context() -> *mut SwsContext;
    fn sws_init_context(
        sws: *mut SwsContext,
        src_filter: *mut SwsFilter,
        dst_filter: *mut SwsFilter,
    ) -> c_int;
    fn sws_freeContext(sws: *mut SwsContext);
    #[allow(clippy::too_many_arguments)]
    fn sws_setColorspaceDetails(
        sws: *mut SwsContext,
        src_coeff: *const c_int,
        src_range: c_int,
        dst_coeff: *const c_int,
        dst_range: c_int,
        brightness: c_int,
        contrast: c_int,
        saturation: c_int,
    ) -> c_int;
    fn sws_scale(
        c: *mut SwsContext,
        src_slice: *const *const u8,
        src_stride: *const c_int,
        src_slice_y: c_int,
        src_slice_h: c_int,
        dst: *const *mut u8,
        dst_stride: *const c_int,
    ) -> c_int;
    fn sws_getCoefficients(colorspace: c_int) -> *const c_int;
}

unsafe extern "C" {
    // --- libavutil (imgutils.h / pixdesc.h / opt.h / mem.h) ---
    fn av_image_alloc(
        pointers: *mut *mut u8,
        linesizes: *mut c_int,
        w: c_int,
        h: c_int,
        pix_fmt: c_int,
        align: c_int,
    ) -> c_int;
    fn av_pix_fmt_desc_get(pix_fmt: c_int) -> *const AVPixFmtDescriptor;
    fn av_opt_set_int(
        obj: *mut c_void,
        name: *const c_char,
        val: i64,
        search_flags: c_int,
    ) -> c_int;
    fn av_freep(ptr: *mut c_void);
}

// ------------------------------------------------------- FFmpeg constants
//
// Values transcribed from the FFmpeg 7.1.5 headers installed on the dev
// host (`/usr/include/aarch64-linux-gnu/lib{swscale,avutil}/…`, probed with
// the C preprocessor) — FFmpeg's public ABI enum values, stable across
// releases by FFmpeg's API policy. The
// `ffmpeg_pixel_format_constants_match_the_headers` test re-checks every
// `AV_PIX_FMT_*` value at runtime against `av_pix_fmt_desc_get(...)->name`
// (which also exercises the descriptor mirror above), so a transcription
// error fails the suite instead of silently mis-scaling.

const SWS_FAST_BILINEAR: c_int = 1;
const SWS_BILINEAR: c_int = 2;
const SWS_BICUBIC: c_int = 4;
const SWS_POINT: c_int = 0x10;
const SWS_AREA: c_int = 0x20;

const SWS_CS_ITU709: c_int = 1;
const SWS_CS_ITU601: c_int = 5;
const SWS_CS_BT2020: c_int = 9;

/// C `#define FIXED_1_0 (1 << 16)` (video-scaler-ffmpeg.c) — the
/// `sws_setColorspaceDetails` contrast/saturation args.
const FIXED_1_0: c_int = 1 << 16;

const AV_PIX_FMT_NONE: c_int = -1;
const AV_PIX_FMT_YUV420P: c_int = 0;
const AV_PIX_FMT_YUYV422: c_int = 1;
const AV_PIX_FMT_YVYU422: c_int = 108;
const AV_PIX_FMT_BGR24: c_int = 3;
const AV_PIX_FMT_YUV422P: c_int = 4;
const AV_PIX_FMT_YUV444P: c_int = 5;
const AV_PIX_FMT_GRAY8: c_int = 8;
const AV_PIX_FMT_UYVY422: c_int = 15;
const AV_PIX_FMT_NV12: c_int = 23;
const AV_PIX_FMT_RGBA: c_int = 26;
const AV_PIX_FMT_BGRA: c_int = 28;
const AV_PIX_FMT_YUVA420P: c_int = 33;
const AV_PIX_FMT_YUV422P10LE: c_int = 64;
const AV_PIX_FMT_YUV420P10LE: c_int = 62;
const AV_PIX_FMT_YUVA422P: c_int = 78;
const AV_PIX_FMT_YUVA444P: c_int = 79;
const AV_PIX_FMT_P010LE: c_int = 158;
const AV_PIX_FMT_YUV444P12LE: c_int = 131;
const AV_PIX_FMT_YUVA444P12LE: c_int = 187;
const AV_PIX_FMT_P216LE: c_int = 202;
const AV_PIX_FMT_P416LE: c_int = 204;

// ------------------------------------------------- the C mapping functions
//
// Transcribed verbatim from video-scaler-ffmpeg.c:87-135 (the subtask's
// pitfall: the output bytes depend on the exact flags/colour setup — do
// NOT "improve" them).

/// C `get_ffmpeg_video_format` (video-scaler-ffmpeg.c:26-84): the OBS
/// `video_format` → `AVPixelFormat` table. `BGRX` → `AV_PIX_FMT_BGRA` (C
/// has no `AV_PIX_FMT_BGRX`); `NONE`/`AYUV` → `AV_PIX_FMT_NONE` (C's
/// explicit cases) and `V210`/`R10L` → `AV_PIX_FMT_NONE` (C's `default`
/// arm — the C switch has no case for them; the typed enum makes every
/// remaining value an explicit arm). `AV_PIX_FMT_NONE` is the Q-10
/// rejection the scaler layer returns as [`ScalerStatus::BadConversion`].
fn get_ffmpeg_video_format(format: VideoFormat) -> c_int {
    match format {
        VideoFormat::I420 => AV_PIX_FMT_YUV420P,
        VideoFormat::Nv12 => AV_PIX_FMT_NV12,
        VideoFormat::Yuy2 => AV_PIX_FMT_YUYV422,
        VideoFormat::Uyvy => AV_PIX_FMT_UYVY422,
        VideoFormat::Yvyu => AV_PIX_FMT_YVYU422,
        VideoFormat::Rgba => AV_PIX_FMT_RGBA,
        VideoFormat::Bgra => AV_PIX_FMT_BGRA,
        VideoFormat::Bgrx => AV_PIX_FMT_BGRA,
        VideoFormat::Y800 => AV_PIX_FMT_GRAY8,
        VideoFormat::I444 => AV_PIX_FMT_YUV444P,
        VideoFormat::I412 => AV_PIX_FMT_YUV444P12LE,
        VideoFormat::Bgr3 => AV_PIX_FMT_BGR24,
        VideoFormat::I422 => AV_PIX_FMT_YUV422P,
        VideoFormat::I210 => AV_PIX_FMT_YUV422P10LE,
        VideoFormat::I40a => AV_PIX_FMT_YUVA420P,
        VideoFormat::I42a => AV_PIX_FMT_YUVA422P,
        VideoFormat::Yuva => AV_PIX_FMT_YUVA444P,
        VideoFormat::Ya2l => AV_PIX_FMT_YUVA444P12LE,
        VideoFormat::I010 => AV_PIX_FMT_YUV420P10LE,
        VideoFormat::P010 => AV_PIX_FMT_P010LE,
        VideoFormat::P216 => AV_PIX_FMT_P216LE,
        VideoFormat::P416 => AV_PIX_FMT_P416LE,
        // C: `case VIDEO_FORMAT_NONE: case VIDEO_FORMAT_AYUV: default:` →
        // `AV_PIX_FMT_NONE`.
        VideoFormat::None | VideoFormat::Ayuv | VideoFormat::V210 | VideoFormat::R10l => {
            AV_PIX_FMT_NONE
        }
    }
}

/// C `get_ffmpeg_scale_type` (video-scaler-ffmpeg.c:87-99): the
/// `video_scale_type` → swscale flags table. **Verbatim** — `DEFAULT` maps
/// to `SWS_FAST_BILINEAR` in the pinned 33.0.1 (the subtask text's
/// "(default `SWS_BICUBIC`)" matches the pre-30 scaler), and `BILINEAR` is
/// `SWS_BILINEAR | SWS_AREA`. C's trailing `return SWS_POINT` covers
/// integers outside the enum — unreachable from the typed
/// [`VideoScaleType`], so the `match` below is exhaustive without it.
fn get_ffmpeg_scale_type(kind: VideoScaleType) -> c_int {
    match kind {
        VideoScaleType::Default => SWS_FAST_BILINEAR,
        VideoScaleType::Point => SWS_POINT,
        VideoScaleType::FastBilinear => SWS_FAST_BILINEAR,
        VideoScaleType::Bilinear => SWS_BILINEAR | SWS_AREA,
        VideoScaleType::Bicubic => SWS_BICUBIC,
    }
}

/// C `get_ffmpeg_coeffs` (video-scaler-ffmpeg.c:101-121): the OBS
/// `video_colorspace` → `sws_getCoefficients` table — DEFAULT/709/SRGB →
/// `SWS_CS_ITU709`, 601 → `SWS_CS_ITU601`, 2100_PQ/2100_HLG →
/// `SWS_CS_BT2020` (C's `default` arm folds into the 709 case; the typed
/// enum enumerates them explicitly).
fn get_ffmpeg_coeffs(colorspace: VideoColorspace) -> *const c_int {
    let id = match colorspace {
        VideoColorspace::Default | VideoColorspace::Cs709 | VideoColorspace::Srgb => SWS_CS_ITU709,
        VideoColorspace::Cs601 => SWS_CS_ITU601,
        VideoColorspace::Cs2100Pq | VideoColorspace::Cs2100Hlg => SWS_CS_BT2020,
    };
    // SAFETY: `id` is one of the three `SWS_CS_*` constants above;
    // `sws_getCoefficients` returns a pointer to libswscale's static
    // coefficient table (valid for the process lifetime — the C reference
    // stores and re-passes the same pointers). An invalid id would return
    // the `SWS_CS_DEFAULT` table (never null); the id here is always valid.
    unsafe { sws_getCoefficients(id) }
}

/// C `get_ffmpeg_range_type` (video-scaler-ffmpeg.c:123-133):
/// `video_range_type` → the swscale range flag — DEFAULT/PARTIAL → 0,
/// FULL → 1. (C's trailing `return 0` covers out-of-enum integers —
/// unreachable from the typed [`VideoRangeType`].)
fn get_ffmpeg_range_type(range: VideoRangeType) -> c_int {
    match range {
        VideoRangeType::Default | VideoRangeType::Partial => 0,
        VideoRangeType::Full => 1,
    }
}

// ------------------------------------------------------------ the scaler
//
// C `struct video_scaler` (video-scaler-ffmpeg.c:28-34) — bzalloc-zeroed
// at create, torn down by `video_scaler_destroy`. The Rust mirror owns the
// same state; [`Drop`] is `video_scaler_destroy`.

/// The swscale-backed scaler (C `struct video_scaler`): a created
/// conversion context + the internal `av_image_alloc` buffers `sws_scale`
/// writes into, copied into the caller's frame plane by plane.
///
/// Created with [`video_scaler_create`] (or the [`factory`] for the
/// [`ScalerFactory`](crate::video_output::ScalerFactory) seam); the
/// concrete type is an implementation detail — callers get
/// `Box<dyn Scaler>` / `Arc<Mutex<dyn Scaler + Send>>`.
///
/// # Send
///
/// [`Send`] is asserted (the factory's `Arc<Mutex<…>>` sharing requires
/// it). Every raw field is **privately owned** — the `SwsContext` from
/// `sws_alloc_context`, the `av_image_alloc` block — and reached only
/// through `&mut self`, so the `Arc<Mutex<…>>` wrapper serialises all use
/// (C's single-consumer contract, S-044 R39). No aliasing exists; moving
/// the struct between threads moves only the pointers (the C objects are
/// heap-resident and not thread-affine). `Sync` is **not** asserted (the
/// `Mutex` provides it).
///
/// SAFETY: see the `unsafe impl Send` block below — this doc comment is
/// its justification.
pub struct VideoScaler {
    /// C `struct SwsContext *swscale` (the `sws_alloc_context` handle;
    /// NULL until created — [`Drop`] guards).
    swscale: *mut SwsContext,
    /// C `int src_height` — the **creation-time** `src->height`, captured
    /// once (C passes this stored value to `sws_scale`, never the current
    /// frame's height: the src frame's geometry must match the creation
    /// `src` info — the trait contract).
    src_height: c_int,
    /// C `int dst_heights[4]` (bzalloc-zeroed; the `has_plane`/
    /// `log2_chroma_h` computation of `video_scaler_create`).
    dst_heights: [c_int; 4],
    /// C `uint8_t *dst_pointers[4]` (the single `av_image_alloc` block —
    /// all four point into it; `av_freep(dst_pointers)` frees it).
    dst_pointers: [*mut u8; 4],
    /// C `int dst_linesizes[4]` (the `av_image_alloc` strides).
    dst_linesizes: [c_int; 4],
    /// The injected [`LogSink`] (C calls `blog(…)` directly; `None` =
    /// messages dropped — the crate-wide convention).
    log: Option<LogSink>,
}

// SAFETY: see the type-level doc above — every raw field is privately
// owned (the `sws_alloc_context` handle, the `av_image_alloc` block) and
// only ever reached through `&mut self`; the factory hands the scaler out
// behind `Arc<Mutex<…>>`, so concurrent use is impossible (C: one consumer
// at a time, S-044 R39). Moving the struct between threads moves pointers
// only; the C objects are heap-resident and not thread-affine.
unsafe impl Send for VideoScaler {}

impl Drop for VideoScaler {
    /// C `video_scaler_destroy` (video-scaler-ffmpeg.c:222-233): free the
    /// swscale context, then the `av_image_alloc` block, then the struct
    /// itself (Rust ownership — nothing to free). The NULL guards mirror
    /// C's bzalloc-zeroed fail path (`sws_freeContext` on a NULL context
    /// / `av_freep` on a NULL plane pointer never runs — C relies on
    /// libswscale tolerating NULL here; the port guards explicitly, the
    /// documented hardening).
    fn drop(&mut self) {
        if !self.swscale.is_null() {
            // SAFETY: `swscale` is either NULL (never created, or the
            // context allocation failed — excluded by the guard) or a live
            // `sws_alloc_context` handle that no one else holds (private
            // field; `&mut self` exclusive access via the `Arc<Mutex<…>>`
            // wrapper). `sws_freeContext` frees exactly this handle once.
            unsafe { sws_freeContext(self.swscale) };
            self.swscale = ptr::null_mut();
        }
        if !self.dst_pointers[0].is_null() {
            // SAFETY: `dst_pointers[0]` is either NULL (av_image_alloc not
            // run or failed — excluded by the guard) or the single block
            // `av_image_alloc` allocated (all four planes point into it).
            // `av_freep` frees `*dst_pointers[0]` — the block — and NULLs
            // the slot, exactly C's `av_freep(scaler->dst_pointers)`.
            unsafe { av_freep(self.dst_pointers.as_mut_ptr().cast::<c_void>()) };
        }
    }
}

impl Scaler for VideoScaler {
    /// C `video_scaler_scale` (video-scaler-ffmpeg.c:235-268): `sws_scale`
    /// into the internal buffers, then the plane-wise copy into the
    /// caller's frame (block copy on equal linesizes, row-wise
    /// `min(scaled, plane)` otherwise — reproduced exactly).
    fn scale(&mut self, dst: &mut VideoFrame, src: &VideoFrame) -> ScalerStatus {
        // C: `if (!scaler) return false` — N/A: `&mut self` is never NULL.
        //
        // SAFETY: `self.swscale` is a live context (`video_scaler_create`
        // returned `Ok`; `Drop` has not run). `src.data`/`src.linesize`
        // and `self.dst_pointers`/`self.dst_linesizes` are arrays of the
        // right shape; `sws_scale` reads the `src_slice[0..n]`/
        // `dst[0..n]` entries for the `n` planes the context was configured
        // with (≤ 4) and writes through the `dst` pointers. The src planes
        // must cover `self.src_height` rows at `src.linesize` stride — the
        // trait contract (the src frame's geometry matches the creation
        // `src` info; C reads the *stored* `src_height`, not the frame's).
        let ret = unsafe {
            sws_scale(
                self.swscale,
                src.data.as_ptr().cast::<*const u8>(),
                src.linesize.as_ptr().cast::<c_int>(),
                0,
                self.src_height,
                self.dst_pointers.as_ptr().cast::<*mut u8>(),
                self.dst_linesizes.as_ptr(),
            )
        };
        if ret <= 0 {
            // C: blog(LOG_ERROR, "video_scaler_scale: sws_scale failed: %d", ret)
            log_line(
                self.log.as_ref(),
                LogLevel::Error,
                &format!("video_scaler_scale: sws_scale failed: {ret}"),
            );
            return ScalerStatus::Failed;
        }

        // C's plane-copy loop (video-scaler-ffmpeg.c:242-266) — plane
        // indices 0..4 (C loops four, not `MAX_AV_PLANES`).
        for plane in 0..4 {
            let src_buf = self.dst_pointers[plane];
            if src_buf.is_null() {
                // C: `if (!scaler->dst_pointers[plane]) continue;`
                continue;
            }
            // C reads the int fields into `size_t` locals (the LP64
            // conversion; sane values only — a negative linesize/height is
            // the same broken state in C).
            let scaled_linesize = self.dst_linesizes[plane] as usize;
            let plane_linesize = dst.linesize[plane] as usize;
            let height = self.dst_heights[plane] as usize;
            let out = dst.data[plane];
            if out.is_null() {
                // Hardening (D-1 spirit): C would `memcpy` into NULL (UB).
                // Unreachable under the trait contract — `dst` is allocated
                // for the scaler's dst geometry (the same format/width/height
                // the internal buffers were).
                return ScalerStatus::Failed;
            }
            if scaled_linesize == plane_linesize {
                // C: `memcpy(dst, src, scaled_linesize * height)` — the
                // product wraps like C's `size_t` (sane geometry only).
                // SAFETY: `src_buf` points into the owned `av_image_alloc`
                // block, which `sws_scale` just filled with
                // `scaled_linesize * height` bytes; `out` points into the
                // caller's plane, which the trait contract guarantees holds
                // at least `plane_linesize * height` bytes — equal to
                // `scaled_linesize * height` on this branch. The regions do
                // not overlap (the internal block is private).
                unsafe {
                    ptr::copy_nonoverlapping(src_buf, out, scaled_linesize.wrapping_mul(height));
                }
            } else {
                // C: row-wise copy of `min(scaled, plane)` linesize bytes.
                let linesize = scaled_linesize.min(plane_linesize);
                for y in 0..height {
                    // SAFETY: as above — row `y` of the internal block
                    // starts at `y * scaled_linesize` (the `av_image_alloc`
                    // stride) and row `y` of the caller's plane at
                    // `y * plane_linesize`; both rows hold at least
                    // `linesize = min(...)` written bytes (`sws_scale`
                    // filled the internal row; the contract sizes the
                    // caller's plane). Non-overlapping (private block).
                    unsafe {
                        ptr::copy_nonoverlapping(
                            src_buf.add(y.wrapping_mul(scaled_linesize)),
                            out.add(y.wrapping_mul(plane_linesize)),
                            linesize,
                        );
                    }
                }
            }
        }

        ScalerStatus::Success
    }
}

/// C `video_scaler_create` (video-scaler-ffmpeg.c:137-220) — the creation
/// sequence, verbatim. `log` carries the [`LogSink`] the C `blog` lines go
/// to (`None` = dropped).
fn create_impl(
    dst: &VideoScaleInfo,
    src: &VideoScaleInfo,
    flags: VideoScaleType,
    log: Option<&LogSink>,
) -> Result<VideoScaler, ScalerStatus> {
    let format_src = get_ffmpeg_video_format(src.format);
    let format_dst = get_ffmpeg_video_format(dst.format);
    let scale_type = get_ffmpeg_scale_type(flags);
    let coeff_src = get_ffmpeg_coeffs(src.colorspace);
    let coeff_dst = get_ffmpeg_coeffs(dst.colorspace);
    let range_src = get_ffmpeg_range_type(src.range);
    let range_dst = get_ffmpeg_range_type(dst.range);

    // C: `if (!scaler_out) return VIDEO_SCALER_FAILED` — N/A: the Rust
    // factory always has somewhere to put the result (`Result`).

    // C: `if (format_src == AV_PIX_FMT_NONE || format_dst == AV_PIX_FMT_NONE)
    //     return VIDEO_SCALER_BAD_CONVERSION;` — the Q-10 rejection.
    if format_src == AV_PIX_FMT_NONE || format_dst == AV_PIX_FMT_NONE {
        return Err(ScalerStatus::BadConversion);
    }

    // C: `scaler = bzalloc(sizeof(struct video_scaler)); scaler->src_height
    // = src->height;` — bzalloc zeroes; the Rust struct starts zeroed/NULL
    // (the u32→i32 `src_height` conversion matches C's `int src_height =
    // src->height`).
    let mut scaler = VideoScaler {
        swscale: ptr::null_mut(),
        src_height: src.height as c_int,
        dst_heights: [0; 4],
        dst_pointers: [ptr::null_mut(); 4],
        dst_linesizes: [0; 4],
        log: log.cloned(),
    };

    // C: `const AVPixFmtDescriptor *desc = av_pix_fmt_desc_get(format_dst);`
    // SAFETY: `format_dst` is a mapped `AVPixelFormat` (the `NONE` check
    // above) — a valid format, so the descriptor is non-NULL (the NULL
    // guard below is the documented hardening for C's NULL-deref UB).
    let desc = unsafe { av_pix_fmt_desc_get(format_dst) };
    if desc.is_null() {
        return Err(ScalerStatus::Failed);
    }

    // C: `bool has_plane[4] = {0}; for i in 0..4: has_plane[desc->comp[i].plane] = 1;`
    let mut has_plane = [false; 4];
    for i in 0..4 {
        // SAFETY: `desc` is a valid descriptor (checked); `comp[0..4]` is
        // in bounds of the mirrored struct.
        let plane = unsafe { (*desc).comp[i].plane };
        // C indexes `has_plane[comp[i].plane]` unconditionally — a plane
        // outside 0..4 would be an OOB write (UB) in C; the port skips it
        // (FFmpeg's descriptors only ever carry planes 0..=3 — the
        // documented hardening).
        if (0..4).contains(&plane) {
            has_plane[plane as usize] = true;
        }
    }

    // C: `scaler->dst_heights[0] = dst->height;` then, per plane 1..4 with
    // a plane, `dst->height >> ((i == 1 || i == 2) ? log2_chroma_h : 0)`
    // (u32 logical shift, stored into the int field).
    scaler.dst_heights[0] = dst.height as c_int;
    // C's loop shape (video-scaler-ffmpeg.c:159-165) — the index drives
    // both the `has_plane` test and the `dst_heights` store.
    #[allow(clippy::needless_range_loop)]
    for i in 1..4 {
        if has_plane[i] {
            let s = if i == 1 || i == 2 {
                // SAFETY: `desc` is valid (checked above); `log2_chroma_h`
                // is a `uint8_t` field of the mirrored descriptor.
                unsafe { (*desc).log2_chroma_h }
            } else {
                0
            };
            scaler.dst_heights[i] = (dst.height >> s) as c_int;
        }
    }

    // C: `ret = av_image_alloc(scaler->dst_pointers, scaler->dst_linesizes,
    // dst->width, dst->height, format_dst, 32); if (ret < 0) { blog(WARNING,
    // "video_scaler_create: av_image_alloc failed: %d", ret); goto fail; }`
    // SAFETY: `format_dst` is valid; the arrays are `[ptr; 4]`/`[c_int; 4]`
    // (C's `uint8_t *pointers[4]`/`int linesizes[4]`); `av_image_alloc`
    // writes the pointers + strides of the single block it allocates and
    // returns ≥ 0 on success. The u32→i32 width/height conversions match
    // C's implicit conversions.
    let ret = unsafe {
        av_image_alloc(
            scaler.dst_pointers.as_mut_ptr(),
            scaler.dst_linesizes.as_mut_ptr(),
            dst.width as c_int,
            dst.height as c_int,
            format_dst,
            32,
        )
    };
    if ret < 0 {
        log_line(
            log,
            LogLevel::Warning,
            &format!("video_scaler_create: av_image_alloc failed: {ret}"),
        );
        // C: `goto fail` → `video_scaler_destroy` (the Drop does exactly
        // that: free whatever was allocated — here nothing yet).
        return Err(ScalerStatus::Failed);
    }

    // C: `scaler->swscale = sws_alloc_context(); if (!scaler->swscale) {
    // blog(ERROR, "video_scaler_create: Could not create swscale"); goto fail; }`
    // SAFETY: `sws_alloc_context` allocates a context (NULL only on OOM —
    // C fails the same way); the handle is owned from here on.
    let swscale = unsafe { sws_alloc_context() };
    if swscale.is_null() {
        log_line(
            log,
            LogLevel::Error,
            "video_scaler_create: Could not create swscale",
        );
        return Err(ScalerStatus::Failed);
    }
    scaler.swscale = swscale;

    // C: the nine `av_opt_set_int(scaler->swscale, name, val, 0)` calls —
    // return values ignored (verbatim; a bad name would be a lib bug, the
    // names are the context's documented options).
    // SAFETY: `swscale` is the live context just allocated; the names are
    // its documented AVOptions; `0` is the search-flags value C passes.
    unsafe {
        av_opt_set_int(
            swscale.cast::<c_void>(),
            c"sws_flags".as_ptr(),
            scale_type.into(),
            0,
        );
        av_opt_set_int(
            swscale.cast::<c_void>(),
            c"srcw".as_ptr(),
            src.width.into(),
            0,
        );
        av_opt_set_int(
            swscale.cast::<c_void>(),
            c"srch".as_ptr(),
            src.height.into(),
            0,
        );
        av_opt_set_int(
            swscale.cast::<c_void>(),
            c"dstw".as_ptr(),
            dst.width.into(),
            0,
        );
        av_opt_set_int(
            swscale.cast::<c_void>(),
            c"dsth".as_ptr(),
            dst.height.into(),
            0,
        );
        av_opt_set_int(
            swscale.cast::<c_void>(),
            c"src_format".as_ptr(),
            format_src.into(),
            0,
        );
        av_opt_set_int(
            swscale.cast::<c_void>(),
            c"dst_format".as_ptr(),
            format_dst.into(),
            0,
        );
        av_opt_set_int(
            swscale.cast::<c_void>(),
            c"src_range".as_ptr(),
            range_src.into(),
            0,
        );
        av_opt_set_int(
            swscale.cast::<c_void>(),
            c"dst_range".as_ptr(),
            range_dst.into(),
            0,
        );
    }

    // C: `if (sws_init_context(scaler->swscale, NULL, NULL) < 0) { blog(ERROR,
    // "video_scaler_create: sws_init_context failed"); goto fail; }`
    // SAFETY: `swscale` is the configured live context; the NULL filters
    // are the C reference's call.
    if unsafe { sws_init_context(swscale, ptr::null_mut(), ptr::null_mut()) } < 0 {
        log_line(
            log,
            LogLevel::Error,
            "video_scaler_create: sws_init_context failed",
        );
        return Err(ScalerStatus::Failed);
    }

    // C: `ret = sws_setColorspaceDetails(scaler->swscale, coeff_src,
    // range_src, coeff_dst, range_dst, 0, FIXED_1_0, FIXED_1_0); if (ret < 0)
    // blog(DEBUG, "...failed, ignoring");` — the failure is ignored (C
    // continues); the port's LogLevel has no Debug variant, so the line
    // goes out at Info (the documented deviation).
    // SAFETY: `coeff_src`/`coeff_dst` point at libswscale's static
    // coefficient tables (process lifetime); `swscale` is live.
    let ret = unsafe {
        sws_setColorspaceDetails(
            swscale, coeff_src, range_src, coeff_dst, range_dst, 0, FIXED_1_0, FIXED_1_0,
        )
    };
    if ret < 0 {
        log_line(
            log,
            LogLevel::Info,
            "video_scaler_create: sws_setColorspaceDetails failed, ignoring",
        );
    }

    // C: `*scaler_out = scaler; return VIDEO_SCALER_SUCCESS;`
    Ok(scaler)
}

/// Emits one C `blog(…)` line through the injected sink (`None` = dropped —
/// the crate-wide [`LogSink`] convention).
fn log_line(log: Option<&LogSink>, level: LogLevel, msg: &str) {
    if let Some(sink) = log {
        sink(level, msg);
    }
}

// ------------------------------------------------------------ public API

/// C `video_scaler_create` (video-scaler.h) — the creation the [`Scaler`]
/// contract documents (P2-03.1 module docs; S-044 R35): `(dst, src,
/// flags)`, returning the swscale-backed [`Scaler`] behind a `Box`.
///
/// `dst`/`src` are the C `struct video_scale_info`
/// ([`VideoScaleInfo`]) — geometry + format + range + colorspace; `flags`
/// is the [`VideoScaleType`] (the flag mapping is [`get_ffmpeg_scale_type`]'s
/// verbatim table — video-io passes `FAST_BILINEAR`, R35).
///
/// # Errors
///
/// [`ScalerStatus::BadConversion`] when either format has no
/// `AVPixelFormat` mapping (`NONE`/`AYUV`/`V210`/`R10L` — the Q-10
/// rejection; the caller logs `video_input_init: Bad scale conversion
/// type`). [`ScalerStatus::Failed`] for any other creation failure
/// (allocation, context init — the caller logs `video_input_init: Failed
/// to create scaler`); the C `blog` diagnostics go through the optional
/// [`LogSink`] ([`factory`] wires one; this bare constructor drops them —
/// the documented deviation).
pub fn video_scaler_create(
    dst: &VideoScaleInfo,
    src: &VideoScaleInfo,
    flags: VideoScaleType,
) -> Result<Box<dyn Scaler>, ScalerStatus> {
    create_impl(dst, src, flags, None).map(|scaler| -> Box<dyn Scaler> { Box::new(scaler) })
}

/// The [`ScalerFactory`](crate::video_output::ScalerFactory) the
/// video-output seam injects (C hard-calls `video_scaler_create`;
/// S-044 §9: the scaler is *injected at construction*). The returned
/// factory calls [`video_scaler_create`] with the R35 arguments
/// `(dst = conv, src = {out.format, out.width, out.height, out.range,
/// out.colorspace}, FAST_BILINEAR)` and wraps the scaler in the
/// `Arc<Mutex<…>>` sharing the factory type requires; `log_sink` (if
/// given) receives the C scaler's `blog` lines (creation failures,
/// `sws_scale` failures).
///
/// # Lock discipline
///
/// The factory runs under the video-output `input` lock (video_output
/// module docs): it is a pure constructor — the only callback it can make
/// is the `log_sink` itself (the same seam video-output calls under the
/// lock; it must not call back into `VideoOutput`).
pub fn factory(log_sink: Option<LogSink>) -> crate::video_output::ScalerFactory {
    Arc::new(move |dst, src, flags| {
        let scaler = create_impl(dst, src, flags, log_sink.as_ref())?;
        Ok(Arc::new(Mutex::new(scaler)))
    })
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enums::VideoFormat;
    use std::ffi::CStr;
    use std::sync::Mutex as StdMutex;

    /// The recorded `(level, message)` pairs, shared with the sink.
    type Lines = Arc<StdMutex<Vec<(LogLevel, String)>>>;

    /// A recording [`LogSink`]: `(level, message)` pairs in order.
    fn recording_sink() -> (LogSink, Lines) {
        let lines = Arc::new(StdMutex::new(Vec::new()));
        let sink_lines = Arc::clone(&lines);
        let sink: LogSink = Arc::new(move |level, msg| {
            sink_lines
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((level, msg.to_owned()));
        });
        (sink, lines)
    }

    fn info(format: VideoFormat, w: u32, h: u32) -> VideoScaleInfo {
        VideoScaleInfo {
            format,
            width: w,
            height: h,
            range: VideoRangeType::Partial,
            colorspace: VideoColorspace::Cs709,
        }
    }

    /// The scale-type table is the C's verbatim (the subtask's pitfall):
    /// DEFAULT → FAST_BILINEAR (the pinned 33.0.1 — not the pre-30
    /// BICUBIC), POINT → SWS_POINT, FAST_BILINEAR → SWS_FAST_BILINEAR,
    /// BILINEAR → SWS_BILINEAR|SWS_AREA, BICUBIC → SWS_BICUBIC.
    #[test]
    fn scale_type_mapping_matches_c_verbatim() {
        assert_eq!(
            get_ffmpeg_scale_type(VideoScaleType::Default),
            SWS_FAST_BILINEAR
        );
        assert_eq!(get_ffmpeg_scale_type(VideoScaleType::Point), SWS_POINT);
        assert_eq!(
            get_ffmpeg_scale_type(VideoScaleType::FastBilinear),
            SWS_FAST_BILINEAR
        );
        assert_eq!(
            get_ffmpeg_scale_type(VideoScaleType::Bilinear),
            SWS_BILINEAR | SWS_AREA
        );
        assert_eq!(get_ffmpeg_scale_type(VideoScaleType::Bicubic), SWS_BICUBIC);
        // The flag values themselves (FFmpeg's public ABI constants).
        assert_eq!(
            (
                SWS_FAST_BILINEAR,
                SWS_BILINEAR,
                SWS_BICUBIC,
                SWS_POINT,
                SWS_AREA
            ),
            (1, 2, 4, 0x10, 0x20)
        );
    }

    /// The colorspace mapping is the C's: the returned coefficient pointers
    /// are libswscale's static tables for the three ids (pointer equality —
    /// `sws_getCoefficients` returns the same table per id).
    #[test]
    fn colorspace_coefficient_mapping_matches_c() {
        // SAFETY: the three `SWS_CS_*` constants are libswscale's documented
        // colorspace ids; `sws_getCoefficients` returns a pointer to its
        // static coefficient table (valid for the process lifetime, never
        // NULL — an invalid id returns the `SWS_CS_DEFAULT` table).
        let itu709 = unsafe { sws_getCoefficients(SWS_CS_ITU709) };
        // SAFETY: as above (the `SWS_CS_ITU601` id).
        let itu601 = unsafe { sws_getCoefficients(SWS_CS_ITU601) };
        // SAFETY: as above (the `SWS_CS_BT2020` id).
        let bt2020 = unsafe { sws_getCoefficients(SWS_CS_BT2020) };
        for cs in [
            VideoColorspace::Default,
            VideoColorspace::Cs709,
            VideoColorspace::Srgb,
        ] {
            assert_eq!(get_ffmpeg_coeffs(cs), itu709, "{cs:?}");
        }
        assert_eq!(get_ffmpeg_coeffs(VideoColorspace::Cs601), itu601);
        assert_eq!(
            get_ffmpeg_coeffs(VideoColorspace::Cs2100Pq),
            bt2020,
            "2100_PQ"
        );
        assert_eq!(
            get_ffmpeg_coeffs(VideoColorspace::Cs2100Hlg),
            bt2020,
            "2100_HLG"
        );
    }

    /// The range mapping is the C's: DEFAULT/PARTIAL → 0, FULL → 1.
    #[test]
    fn range_mapping_matches_c() {
        assert_eq!(get_ffmpeg_range_type(VideoRangeType::Default), 0);
        assert_eq!(get_ffmpeg_range_type(VideoRangeType::Partial), 0);
        assert_eq!(get_ffmpeg_range_type(VideoRangeType::Full), 1);
    }

    /// The format table is the C's — every mapped format, plus the four
    /// `AV_PIX_FMT_NONE` rejections (NONE/AYUV explicit in C; V210/R10L
    /// via C's `default` arm).
    #[test]
    fn video_format_mapping_matches_c() {
        let mapped = [
            (VideoFormat::I420, AV_PIX_FMT_YUV420P),
            (VideoFormat::Nv12, AV_PIX_FMT_NV12),
            (VideoFormat::Yuy2, AV_PIX_FMT_YUYV422),
            (VideoFormat::Uyvy, AV_PIX_FMT_UYVY422),
            (VideoFormat::Yvyu, AV_PIX_FMT_YVYU422),
            (VideoFormat::Rgba, AV_PIX_FMT_RGBA),
            (VideoFormat::Bgra, AV_PIX_FMT_BGRA),
            (VideoFormat::Bgrx, AV_PIX_FMT_BGRA),
            (VideoFormat::Y800, AV_PIX_FMT_GRAY8),
            (VideoFormat::I444, AV_PIX_FMT_YUV444P),
            (VideoFormat::I412, AV_PIX_FMT_YUV444P12LE),
            (VideoFormat::Bgr3, AV_PIX_FMT_BGR24),
            (VideoFormat::I422, AV_PIX_FMT_YUV422P),
            (VideoFormat::I210, AV_PIX_FMT_YUV422P10LE),
            (VideoFormat::I40a, AV_PIX_FMT_YUVA420P),
            (VideoFormat::I42a, AV_PIX_FMT_YUVA422P),
            (VideoFormat::Yuva, AV_PIX_FMT_YUVA444P),
            (VideoFormat::Ya2l, AV_PIX_FMT_YUVA444P12LE),
            (VideoFormat::I010, AV_PIX_FMT_YUV420P10LE),
            (VideoFormat::P010, AV_PIX_FMT_P010LE),
            (VideoFormat::P216, AV_PIX_FMT_P216LE),
            (VideoFormat::P416, AV_PIX_FMT_P416LE),
        ];
        for (format, expected) in mapped {
            assert_eq!(
                get_ffmpeg_video_format(format),
                expected,
                "{format:?} must map to {expected}"
            );
        }
        for format in [
            VideoFormat::None,
            VideoFormat::Ayuv,
            VideoFormat::V210,
            VideoFormat::R10l,
        ] {
            assert_eq!(
                get_ffmpeg_video_format(format),
                AV_PIX_FMT_NONE,
                "{format:?} must map to AV_PIX_FMT_NONE"
            );
        }
    }

    /// The transcribed `AV_PIX_FMT_*` constants match the installed
    /// FFmpeg's own names — `av_pix_fmt_desc_get(value)->name` is the
    /// ground truth, which also exercises the `AVPixFmtDescriptor` mirror
    /// (a wrong mirror reads a garbage name or faults).
    #[test]
    fn ffmpeg_pixel_format_constants_match_the_headers() {
        let expected = [
            (AV_PIX_FMT_YUV420P, "yuv420p"),
            (AV_PIX_FMT_NV12, "nv12"),
            (AV_PIX_FMT_YUYV422, "yuyv422"),
            (AV_PIX_FMT_UYVY422, "uyvy422"),
            (AV_PIX_FMT_YVYU422, "yvyu422"),
            (AV_PIX_FMT_RGBA, "rgba"),
            (AV_PIX_FMT_BGRA, "bgra"),
            (AV_PIX_FMT_GRAY8, "gray"),
            (AV_PIX_FMT_YUV444P, "yuv444p"),
            (AV_PIX_FMT_YUV444P12LE, "yuv444p12le"),
            (AV_PIX_FMT_BGR24, "bgr24"),
            (AV_PIX_FMT_YUV422P, "yuv422p"),
            (AV_PIX_FMT_YUV422P10LE, "yuv422p10le"),
            (AV_PIX_FMT_YUVA420P, "yuva420p"),
            (AV_PIX_FMT_YUVA422P, "yuva422p"),
            (AV_PIX_FMT_YUVA444P, "yuva444p"),
            (AV_PIX_FMT_YUVA444P12LE, "yuva444p12le"),
            (AV_PIX_FMT_YUV420P10LE, "yuv420p10le"),
            (AV_PIX_FMT_P010LE, "p010le"),
            (AV_PIX_FMT_P216LE, "p216le"),
            (AV_PIX_FMT_P416LE, "p416le"),
        ];
        for (value, name) in expected {
            // SAFETY: `value` is one of the constants under test — all
            // valid `AVPixelFormat` values (that is what this test proves;
            // the descriptor is non-NULL for every valid format).
            let desc = unsafe { av_pix_fmt_desc_get(value) };
            assert!(!desc.is_null(), "AV_PIX_FMT {value} must have a descriptor");
            // SAFETY: `desc` is non-NULL (checked); `name` is a NUL-terminated
            // C string owned by libavutil (process lifetime).
            let got = unsafe { CStr::from_ptr((*desc).name) };
            assert_eq!(got.to_str(), Ok(name), "AV_PIX_FMT {value} must be {name}");
        }
    }

    /// Q-10 / R35: a `NONE`-format conversion (or AYUV / V210 / R10L —
    /// every `AV_PIX_FMT_NONE` mapping) is rejected at creation with
    /// `BadConversion`, on either side.
    #[test]
    fn create_rejects_none_conversions() {
        for format in [
            VideoFormat::None,
            VideoFormat::Ayuv,
            VideoFormat::V210,
            VideoFormat::R10l,
        ] {
            let dst = info(VideoFormat::I420, 8, 8);
            let bad = info(format, 8, 8);
            assert_eq!(
                create_impl(&dst, &bad, VideoScaleType::FastBilinear, None).err(),
                Some(ScalerStatus::BadConversion),
                "dst {format:?} must be BadConversion"
            );
            let src = info(format, 8, 8);
            assert_eq!(
                create_impl(&bad, &src, VideoScaleType::FastBilinear, None).err(),
                Some(ScalerStatus::BadConversion),
                "src {format:?} must be BadConversion"
            );
        }
    }

    /// A successful creation + a scale through the trait object (the
    /// P2-03.1 seam): I420 8x8 → I420 4x4, `Success`, and the output
    /// plane 0 was written (the internal buffer's content reached the
    /// caller's frame).
    #[test]
    fn create_ok_and_scale_through_the_trait() {
        let dst = info(VideoFormat::I420, 4, 4);
        let src = info(VideoFormat::I420, 8, 8);
        let mut scaler: Box<dyn Scaler> =
            video_scaler_create(&dst, &src, VideoScaleType::FastBilinear).expect("I420 8x8→4x4");

        let mut src_frame = VideoFrame::default();
        let mut dst_frame = VideoFrame::default();
        crate::frame::video_frame_init(&mut src_frame, VideoFormat::I420 as i32, 8, 8)
            .expect("src allocates");
        crate::frame::video_frame_init(&mut dst_frame, VideoFormat::I420 as i32, 4, 4)
            .expect("dst allocates");
        // Fill the source with a deterministic pattern (any bytes work —
        // the golden comparison against the C lives in the version-gated
        // `tests/scaler_golden.rs` + the `scaler_ref_compare` example).
        // ALL planes: an uninitialized chroma
        // plane would make the YUV→YUV output vary with garbage (the C
        // scaler runs the colourspace matrix even for a same-format
        // conversion).
        // SAFETY: the frame block covers linesize[0] * 8 bytes for plane 0
        // and linesize[i] * 4 for the chroma planes (video_frame_init, R23;
        // I420 8x8 → planes 8x8 / 4x4 / 4x4); writing them is in bounds.
        unsafe {
            std::slice::from_raw_parts_mut(src_frame.data[0], src_frame.linesize[0] as usize * 8)
                .fill(0x80);
            for plane in 1..3 {
                std::slice::from_raw_parts_mut(
                    src_frame.data[plane],
                    src_frame.linesize[plane] as usize * 4,
                )
                .fill(0x80);
            }
        }

        assert_eq!(
            scaler.scale(&mut dst_frame, &src_frame),
            ScalerStatus::Success
        );
        // A constant 0x80 YUV source scales to ~0x80 luma everywhere: the
        // first row of the output plane 0 must have been written (all
        // bytes set — a 4-wide row of the same value).
        // SAFETY: the dst frame covers linesize[0] * 4 bytes for plane 0;
        // reading the first row is in bounds.
        let row = unsafe {
            std::slice::from_raw_parts(dst_frame.data[0], dst_frame.linesize[0] as usize)
        };
        assert!(!row.is_empty(), "plane 0 row must exist");
        assert!(
            row.iter().all(|&b| (0x70..=0x90).contains(&b)),
            "a 0x80 (neutral-chroma) source must scale to ~0x80 luma, got {row:?}"
        );

        crate::frame::video_frame_free(&mut src_frame);
        crate::frame::video_frame_free(&mut dst_frame);
    }

    /// The C `blog` lines reach the injected sink: a geometry that fails
    /// `av_image_alloc` (width wrapping negative through the u32→i32
    /// conversion, as C's does) logs the WARNING line verbatim and returns
    /// `Failed`.
    #[test]
    fn create_failure_logs_the_c_blog_lines() {
        let (sink, lines) = recording_sink();
        let dst = info(VideoFormat::I420, u32::MAX, 8);
        let src = info(VideoFormat::I420, 8, 8);
        let err = create_impl(&dst, &src, VideoScaleType::FastBilinear, Some(&sink))
            .err()
            .expect("u32::MAX width must fail av_image_alloc");
        assert_eq!(err, ScalerStatus::Failed);
        let lines = lines.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(lines.len(), 1, "exactly the av_image_alloc WARNING line");
        assert_eq!(lines[0].0, LogLevel::Warning);
        assert!(
            lines[0]
                .1
                .starts_with("video_scaler_create: av_image_alloc failed: "),
            "verbatim C line, got {:?}",
            lines[0].1
        );
    }

    /// The `Send` assertion (the factory's `Arc<Mutex<dyn Scaler + Send>>`
    /// requires it) — a compile-time check: the concrete type crosses the
    /// sharing wrapper.
    #[test]
    fn scaler_is_send_behind_the_factory_sharing() {
        fn assert_send<T: Send>() {}
        assert_send::<VideoScaler>();
        let scaler = VideoScaler {
            swscale: ptr::null_mut(),
            src_height: 0,
            dst_heights: [0; 4],
            dst_pointers: [ptr::null_mut(); 4],
            dst_linesizes: [0; 4],
            log: None,
        };
        let shared: Arc<Mutex<dyn Scaler + Send>> = Arc::new(Mutex::new(scaler));
        // Drop runs the C cleanup (both NULL here — no-ops).
        drop(shared);
    }

    /// Drop on a created scaler frees the context + the internal block
    /// without crashing (the C `video_scaler_destroy` path; a leak/double
    /// free would show up here or under the alloc counters — the C side is
    /// covered by the harness's valgrind-clean runs).
    #[test]
    fn drop_of_a_created_scaler_is_clean() {
        let dst = info(VideoFormat::I420, 8, 8);
        let src = info(VideoFormat::I420, 8, 8);
        let scaler = create_impl(&dst, &src, VideoScaleType::Default, None).expect("creates");
        assert!(!scaler.swscale.is_null());
        assert!(!scaler.dst_pointers[0].is_null());
        drop(scaler); // Drop: sws_freeContext + av_freep — no crash, no double free
    }
}
