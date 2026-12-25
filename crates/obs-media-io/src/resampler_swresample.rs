//! The swresample-backed [`Resampler`] (P2-06.2): the port of
//! `libobs/media-io/audio-resampler-ffmpeg.c` (218 lines) onto the
//! P2-06.1 [`Resampler`](crate::resampler::Resampler) trait seam.
//!
//! Reference (read-only pin, OBS 33.0.1):
//! `libobs/media-io/audio-resampler-ffmpeg.c` + `audio-resampler.h`. The
//! speaker-layout → swr channel mapping, the format mapping
//! ([`convert_audio_format`], C `convert_audio_format`) and the ts-offset
//! arithmetic (the `swr_get_delay` / `av_rescale_rnd` pair in
//! `audio_resampler_resample`) are copied **verbatim** from the pinned C —
//! do not "improve" them (the output depends on the exact mapping/flags;
//! the pinned C is authoritative).
//!
//! ## The layout path the pinned C takes
//!
//! The C is version-conditional on `LIBSWRESAMPLE_VERSION_INT` vs
//! `AV_VERSION_INT(4, 5, 100)`:
//!
//! - **old API** (< 4.5.100): `convert_speaker_layout` (the
//!   [`SPEAKER_TO_AV_CHANNEL_LAYOUT`](crate::resampler::SPEAKER_TO_AV_CHANNEL_LAYOUT)
//!   mask table) + `swr_alloc_set_opts`;
//! - **new API** (>= 4.5.100): `av_channel_layout_default(&layout,
//!   get_audio_channels(speakers))` for both ends, with a
//!   `SPEAKERS_4POINT1` override to `AV_CHANNEL_LAYOUT_4POINT1` on each
//!   side, then `swr_alloc_set_opts2`.
//!
//! This port implements the **new-API path**: the host FFmpeg is 7.1.5
//! (libswresample 5.3.100 >= 4.5.100), and the installed
//! `version_major.h` confirms `LIBSWRESAMPLE_VERSION_MAJOR 5`. The old-API
//! table stays in `resampler.rs` (P2-06.3 goldens) but is not used here.
//!
//! ## Feature gate + build
//!
//! `obs-media-io` is a CORE crate: the default build stays pure Rust and
//! portable. This module is behind the `swresample` Cargo feature;
//! `build.rs` pkg-configs `libswresample` + `libavutil` only when the
//! feature is on (hard-fail with an install hint when on-but-absent).
//! Link flags come from build.rs (pkg-config `--libs`), **not** `#[link]`
//! (pkg-config supplies the search paths; both would double-link) — the
//! P2-03.2 justification. No `swresample`/`ffmpeg` crate dependency
//! (ADR 0005): raw `extern "C"` decls for the swr_*/av_* surface, with the
//! `SWR_*`/`AV_SAMPLE_FMT_*`/layout constants transcribed from the
//! installed FFmpeg 7.1.5 headers
//! (`/usr/include/aarch64-linux-gnu/libswresample/`,
//! `/usr/include/aarch64-linux-gnu/libavutil/`) and re-verified at runtime
//! against the linked library where feasible
//! ([`ffi::tests::constants_match_the_installed_headers`]).
//!
//! ## The 1-LSB Done-when (P2-06.2)
//!
//! The subtask's Done-when is "output within **1 LSB** of C for 5
//! conversions" — a tolerance comparison, not byte-exact hashes (the
//! P2-03.2 scaler was byte-exact). Definition applied uniformly (the
//! comparison harness `test/swresample-ref/`): per-sample max absolute
//! deviation ≤ 1 code of the **destination** sample format — s16: 1
//! (≈ 1/32768 of full scale), s32: 1 (≈ 1/2^31), u8: 1, f32: 2^-23
//! (≈ 1.19e-7, 1 ULP at full scale; audio magnitudes stay ≤ ~1). Both
//! sides run the **same** libswresample 7.1.5 on this host with identical
//! parameters, so the honest expectation is byte-identical output; the
//! harness reports which it actually is (byte-identical vs genuinely
//! ≤ 1 LSB) — see the P2-06.2 implementer report.
//!
//! ## Dropped C diagnostics (`blog()`) — documented deviation
//!
//! The pinned C emits four `blog()` diagnostics that this port does
//! **not** emit: C:134 `blog(LOG_ERROR, "swr_alloc_set_opts failed")`,
//! C:156 `blog(LOG_DEBUG, "swr_set_matrix failed for mono upmix")`,
//! C:161 `blog(LOG_ERROR, "avresample_open failed: error code %d")` and
//! C:209 `blog(LOG_ERROR, "swr_convert failed: %d")`. The frozen P2-06.1
//! [`Resampler`] trait carries no log sink (the trait is frozen — adding
//! one would expand its scope), so there is nothing to report the lines
//! through. The failure *outcomes* are preserved verbatim —
//! `Err(ResamplerError::Create)` for the two creation failures, the
//! ignored non-fatal mono-upmix result (C: the DEBUG log is the only
//! effect), and `Err(ResamplerError::Convert)` for the `swr_convert`
//! failure — only the log lines are dropped.

use std::ffi::{c_int, c_void};
use std::ptr;

use crate::audio::{get_audio_channels, is_audio_planar};
use crate::enums::{AudioFormat, MAX_AV_PLANES, ResampleInfo, SpeakerLayout};
use crate::resampler::{MONO_UPMIX_MATRIX, ResampleOutcome, Resampler, ResamplerError};

/// The swresample / libavutil FFI surface (P2-06.2, ADR 0005 raw-FFI
/// rule — no `swresample`/`ffmpeg` crate). Declarations transcribed from
/// the installed FFmpeg 7.1.5 headers; constants re-verified at runtime
/// against the linked library (see the `tests` module below).
pub mod ffi {
    #![allow(dead_code)] // surface kept whole; not every entry is used yet

    use std::ffi::{c_int, c_void};
    use std::ptr;

    /// `enum AVSampleFormat` values (libavutil/samplefmt.h, FFmpeg 7.1.5 —
    /// transcribed from the header text, verified at runtime below).
    /// Note the `DBL = 4` gap: the planar formats start at 5.
    pub const AV_SAMPLE_FMT_U8: c_int = 0;
    pub const AV_SAMPLE_FMT_S16: c_int = 1;
    pub const AV_SAMPLE_FMT_S32: c_int = 2;
    pub const AV_SAMPLE_FMT_FLT: c_int = 3;
    pub const AV_SAMPLE_FMT_U8P: c_int = 5;
    pub const AV_SAMPLE_FMT_S16P: c_int = 6;
    pub const AV_SAMPLE_FMT_S32P: c_int = 7;
    pub const AV_SAMPLE_FMT_FLTP: c_int = 8;

    /// `AV_ROUND_UP` (libavutil/mathematics.h).
    pub const AV_ROUND_UP: c_int = 3;

    /// `AV_CHANNEL_ORDER_NATIVE` (libavutil/channel_layout.h
    /// `enum AVChannelOrder`: UNSPEC = 0, NATIVE = 1).
    pub const AV_CHANNEL_ORDER_NATIVE: c_int = 1;

    /// `AV_CH_LAYOUT_MONO` (channel_layout.h: `AV_CH_FRONT_CENTER` =
    /// `1 << AV_CHAN_FRONT_CENTER` = `1 << 2`) — FFmpeg's mono layout is
    /// the **center** channel. Verified at runtime below.
    pub const AV_CH_LAYOUT_MONO: u64 = 0x4;
    /// `AV_CH_LAYOUT_4POINT1` (channel_layout.h:
    /// `4POINT0 | LOW_FREQUENCY` = FL|FR|FC|BACK_CENTER|LFE =
    /// `0x1 | 0x2 | 0x4 | 0x100 | 0x8`). Verified at runtime below.
    pub const AV_CH_LAYOUT_4POINT1: u64 = 0x10F;

    /// The `u` union of `AVChannelLayout` (channel_layout.h — `mask` for
    /// NATIVE order, `map` for CUSTOM/UNSPEC-with-map). Only `mask` is
    /// ever read here (the pinned C only builds NATIVE-order layouts).
    #[repr(C)]
    pub union AvChannelLayoutU {
        pub mask: u64,
        pub map: *mut c_void,
    }

    /// `AVChannelLayout` (libavutil/channel_layout.h, FFmpeg 7.1.5):
    /// `enum AVChannelOrder order` (int), `int nb_channels`, the `u`
    /// union (8 bytes on LP64), `void *opaque`.
    #[repr(C)]
    pub struct AvChannelLayout {
        pub order: c_int,
        pub nb_channels: c_int,
        pub u: AvChannelLayoutU,
        pub opaque: *mut c_void,
    }

    /// The `AV_CHANNEL_LAYOUT_MONO` compound literal
    /// (`AV_CHANNEL_LAYOUT_MASK(1, AV_CH_LAYOUT_MONO)`).
    pub const AV_CHANNEL_LAYOUT_MONO: AvChannelLayout = AvChannelLayout {
        order: AV_CHANNEL_ORDER_NATIVE,
        nb_channels: 1,
        u: AvChannelLayoutU {
            mask: AV_CH_LAYOUT_MONO,
        },
        opaque: ptr::null_mut(),
    };

    /// The `AV_CHANNEL_LAYOUT_4POINT1` compound literal
    /// (`AV_CHANNEL_LAYOUT_MASK(5, AV_CH_LAYOUT_4POINT1)`) — the C's
    /// `SPEAKERS_4POINT1` override.
    pub const AV_CHANNEL_LAYOUT_4POINT1: AvChannelLayout = AvChannelLayout {
        order: AV_CHANNEL_ORDER_NATIVE,
        nb_channels: 5,
        u: AvChannelLayoutU {
            mask: AV_CH_LAYOUT_4POINT1,
        },
        opaque: ptr::null_mut(),
    };

    unsafe extern "C" {
        /// `int swr_alloc_set_opts2(struct SwrContext **ps, const
        /// AVChannelLayout *out_ch_layout, enum AVSampleFormat
        /// out_sample_fmt, int out_sample_rate, const AVChannelLayout
        /// *in_ch_layout, enum AVSampleFormat in_sample_fmt, int
        /// in_sample_rate, int log_offset, void *log_ctx)`
        /// (libswresample/swresample.h). On error the context is freed
        /// and `*ps` set to NULL (header doc). `SwrContext` is opaque —
        /// carried as `*mut c_void`.
        pub fn swr_alloc_set_opts2(
            ps: *mut *mut c_void,
            out_ch_layout: *const AvChannelLayout,
            out_sample_fmt: c_int,
            out_sample_rate: c_int,
            in_ch_layout: *const AvChannelLayout,
            in_sample_fmt: c_int,
            in_sample_rate: c_int,
            log_offset: c_int,
            log_ctx: *mut c_void,
        ) -> c_int;

        /// `int swr_init(struct SwrContext *s)`.
        pub fn swr_init(s: *mut c_void) -> c_int;

        /// `void swr_free(struct SwrContext **s)`.
        pub fn swr_free(s: *mut *mut c_void);

        /// `int swr_set_matrix(struct SwrContext *s, const double
        /// *matrix, int stride)`.
        pub fn swr_set_matrix(s: *mut c_void, matrix: *const f64, stride: c_int) -> c_int;

        /// `int64_t swr_get_delay(struct SwrContext *s, int64_t base)`.
        pub fn swr_get_delay(s: *mut c_void, base: i64) -> i64;

        /// `int swr_convert(struct SwrContext *s, uint8_t *const *out,
        /// int out_count, const uint8_t *const *in, int in_count)`.
        pub fn swr_convert(
            s: *mut c_void,
            out: *mut *mut u8,
            out_count: c_int,
            r#in: *const *const u8,
            in_count: c_int,
        ) -> c_int;

        /// `void av_channel_layout_default(AVChannelLayout *ch_layout,
        /// int nb_channels)` (libavutil/channel_layout.h).
        pub fn av_channel_layout_default(ch_layout: *mut AvChannelLayout, nb_channels: c_int);

        /// `int av_channel_layout_compare(const AVChannelLayout *chl,
        /// const AVChannelLayout *chl1)` (libavutil/channel_layout.h).
        pub fn av_channel_layout_compare(
            chl: *const AvChannelLayout,
            chl1: *const AvChannelLayout,
        ) -> c_int;

        /// `int64_t av_rescale_rnd(int64_t a, int64_t b, int64_t c, enum
        /// AVRounding round)` (libavutil/mathematics.h).
        pub fn av_rescale_rnd(a: i64, b: i64, c: i64, r: c_int) -> i64;

        /// `int av_samples_alloc(uint8_t **audio_data, int *linesize,
        /// int nb_channels, int nb_samples, enum AVSampleFormat
        /// sample_fmt, int align)` (libavutil/samplefmt.h).
        pub fn av_samples_alloc(
            audio_data: *mut *mut u8,
            linesize: *mut c_int,
            nb_channels: c_int,
            nb_samples: c_int,
            sample_fmt: c_int,
            align: c_int,
        ) -> c_int;

        /// `void av_freep(void *p)` (libavutil/mem.h) — frees `*(void **)p`
        /// and NULLs it.
        pub fn av_freep(p: *mut c_void);

        /// `const char *av_get_sample_fmt_name(enum AVSampleFormat
        /// sample_fmt)` (libavutil/samplefmt.h) — used by the runtime
        /// constant verification only.
        pub fn av_get_sample_fmt_name(sample_fmt: c_int) -> *const std::os::raw::c_char;

        /// `int av_channel_layout_describe(const AVChannelLayout
        /// *ch_layout, char *buf, size_t buf_size)`
        /// (libavutil/channel_layout.h) — runtime constant verification.
        pub fn av_channel_layout_describe(
            ch_layout: *const AvChannelLayout,
            buf: *mut std::os::raw::c_char,
            buf_size: usize,
        ) -> c_int;
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::ffi::CStr;

        /// The P2-03.2 `ffmpeg_pixel_format_constants_match_the_headers`
        /// pattern: the transcribed `AV_SAMPLE_FMT_*` values are checked
        /// against the **linked** library's own name table (not against
        /// recollection), and the layout/order/rounding constants against
        /// the library's own constructors and describer.
        #[test]
        fn constants_match_the_installed_headers() {
            // av_get_sample_fmt_name returns the canonical name for each
            // enum value; map back through the transcribed constants.
            let named = [
                (AV_SAMPLE_FMT_U8, "u8"),
                (AV_SAMPLE_FMT_S16, "s16"),
                (AV_SAMPLE_FMT_S32, "s32"),
                (AV_SAMPLE_FMT_FLT, "flt"),
                (AV_SAMPLE_FMT_U8P, "u8p"),
                (AV_SAMPLE_FMT_S16P, "s16p"),
                (AV_SAMPLE_FMT_S32P, "s32p"),
                (AV_SAMPLE_FMT_FLTP, "fltp"),
            ];
            for &(value, name) in named.iter() {
                // SAFETY: `value` is one of the transcribed AVSampleFormat
                // constants; av_get_sample_fmt_name returns a static NUL-
                // terminated string (or NULL for an invalid fmt).
                let c_name = unsafe { av_get_sample_fmt_name(value) };
                assert!(!c_name.is_null(), "fmt {value} has no name");
                // SAFETY: the returned pointer is a static NUL-terminated
                // string owned by libavutil.
                let got = unsafe { CStr::from_ptr(c_name) }.to_str().unwrap();
                assert_eq!(got, name, "AV_SAMPLE_FMT value {value}");
            }

            // AV_CHANNEL_ORDER_NATIVE: av_channel_layout_default builds a
            // NATIVE-order layout for small channel counts.
            let mut layout = AvChannelLayout {
                order: 0,
                nb_channels: 0,
                u: AvChannelLayoutU { mask: 0 },
                opaque: ptr::null_mut(),
            };
            // SAFETY: `layout` is a valid, fully-initialized AVChannelLayout
            // with nb_channels 2 (NATIVE order, no map allocation).
            unsafe { av_channel_layout_default(&mut layout, 2) };
            assert_eq!(layout.order, AV_CHANNEL_ORDER_NATIVE);
            assert_eq!(layout.nb_channels, 2);

            // AV_CH_LAYOUT_MONO: the library's own 1-channel default
            // layout must equal the transcribed AV_CHANNEL_LAYOUT_MONO
            // compound literal, and the describer must call it "mono".
            let mut mono = AvChannelLayout {
                order: 0,
                nb_channels: 0,
                u: AvChannelLayoutU { mask: 0 },
                opaque: ptr::null_mut(),
            };
            // SAFETY: valid AVChannelLayout storage; 1 channel is NATIVE
            // order (no allocation).
            unsafe { av_channel_layout_default(&mut mono, 1) };
            // SAFETY: `mono` was just initialized by av_channel_layout_default
            // (NATIVE order — the `mask` arm is the live one).
            let mono_mask = unsafe { mono.u.mask };
            assert_eq!(mono_mask, AV_CH_LAYOUT_MONO);
            // SAFETY: both layouts are initialized (NATIVE order, no owned
            // map); av_channel_layout_compare only reads them.
            let mono_cmp = unsafe { av_channel_layout_compare(&mono, &AV_CHANNEL_LAYOUT_MONO) };
            assert_eq!(mono_cmp, 0);
            let mut buf: [std::os::raw::c_char; 64] = [0; 64];
            // SAFETY: `mono` is initialized; `buf` is 64 bytes, far more
            // than the describer writes for a 1-channel layout.
            unsafe { av_channel_layout_describe(&mono, buf.as_mut_ptr(), buf.len()) };
            // SAFETY: the describer NUL-terminated the buffer on success.
            let mono_desc = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_str().unwrap();
            assert_eq!(mono_desc, "mono");

            // AV_CH_LAYOUT_4POINT1: the transcribed mask must describe as
            // "4.1" through the library's own describer (this is the mask
            // the C's SPEAKERS_4POINT1 override installs).
            // SAFETY: `buf` is 64 bytes; the describer NUL-terminates.
            unsafe {
                av_channel_layout_describe(&AV_CHANNEL_LAYOUT_4POINT1, buf.as_mut_ptr(), buf.len())
            };
            // SAFETY: the describer NUL-terminated the buffer on success.
            let four_one_desc = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_str().unwrap();
            assert_eq!(four_one_desc, "4.1");

            // AV_ROUND_UP = 3: behavioural check — av_rescale_rnd(1, 1, 2)
            // is 0.5, which rounds UP to 1 (toward zero would give 0).
            // SAFETY: av_rescale_rnd is a pure function of its arguments.
            let rounded = unsafe { av_rescale_rnd(1, 1, 2, AV_ROUND_UP) };
            assert_eq!(rounded, 1, "AV_ROUND_UP must round 0.5 up");
        }
    }
}

/// C `convert_audio_format` (audio-resampler-ffmpeg.c) — the format
/// mapping, verbatim. The C switch has no `default` arm; its trailing
/// "shouldn't get here" `return AV_SAMPLE_FMT_S16` covers values outside
/// the enum, which Rust's exhaustive `match` makes unreachable (the
/// `AudioFormat` mirror has exactly the nine C enumerators).
fn convert_audio_format(format: AudioFormat) -> c_int {
    match format {
        AudioFormat::Unknown => ffi::AV_SAMPLE_FMT_S16,
        AudioFormat::U8Bit => ffi::AV_SAMPLE_FMT_U8,
        AudioFormat::Bit16 => ffi::AV_SAMPLE_FMT_S16,
        AudioFormat::Bit32 => ffi::AV_SAMPLE_FMT_S32,
        AudioFormat::Float => ffi::AV_SAMPLE_FMT_FLT,
        AudioFormat::U8BitPlanar => ffi::AV_SAMPLE_FMT_U8P,
        AudioFormat::Bit16Planar => ffi::AV_SAMPLE_FMT_S16P,
        AudioFormat::Bit32Planar => ffi::AV_SAMPLE_FMT_S32P,
        AudioFormat::FloatPlanar => ffi::AV_SAMPLE_FMT_FLTP,
    }
}

/// C `struct audio_resampler` (audio-resampler-ffmpeg.c) — the field
/// mirror, new-API (>= 4.5.100) variant: the `AVChannelLayout` pair
/// instead of the old `uint64_t` layout masks. The `opened` flag has no
/// Rust counterpart (drop is the destructor); `src_info` is the one field
/// C does not carry (the [`Resampler::sample_info`](crate::resampler::Resampler::sample_info)
/// accessor needs the `src` side; C's consumers each keep their own copy).
pub struct SwresampleResampler {
    /// The `src` creation argument (the trait's `sample_info()`).
    src_info: ResampleInfo,
    /// C `struct SwrContext *context` (opaque).
    context: *mut c_void,
    /// C `uint32_t input_freq`.
    input_freq: u32,
    /// C `enum AVSampleFormat input_format` — C stores it but reads it
    /// only at creation; kept for the struct mirror.
    #[allow(dead_code)]
    input_format: c_int,
    /// C `uint8_t *output_buffer[MAX_AV_PLANES]` — owned by the
    /// resampler, (re)allocated by `av_samples_alloc`, freed by drop.
    output_buffer: [*mut u8; MAX_AV_PLANES],
    /// C `enum AVSampleFormat output_format`.
    output_format: c_int,
    /// C `int output_size` — the allocated output capacity in frames.
    output_size: c_int,
    /// C `uint32_t output_ch` (`get_audio_channels(dst.speakers)`).
    output_ch: u32,
    /// C `uint32_t output_freq` (`dst.samples_per_sec`).
    output_freq: u32,
    /// C `uint32_t output_planes` (`is_audio_planar ? output_ch : 1`).
    output_planes: usize,
    /// C `AVChannelLayout input_ch_layout` / `output_ch_layout` (the
    /// new-API path keeps both by value; NATIVE order — no owned map).
    /// Written at creation (the `swr_alloc_set_opts2` arguments), never
    /// read afterwards — kept for the struct mirror.
    #[allow(dead_code)]
    input_ch_layout: ffi::AvChannelLayout,
    #[allow(dead_code)]
    output_ch_layout: ffi::AvChannelLayout,
}

impl SwresampleResampler {
    /// C `audio_resampler_destroy` — `swr_free(&context)` +
    /// `av_freep(&output_buffer[0])` (each NULL-guarded in C; the context
    /// is non-NULL by construction here).
    fn destroy(&mut self) {
        // SAFETY: `self.context` is a live SwrContext owned by this
        // resampler (or NULL, guarded); swr_free takes the address of the
        // handle and NULLs it. `output_buffer[0]` points to memory
        // allocated by av_samples_alloc (or NULL, guarded); av_freep frees
        // and NULLs it. No other live references to these pointers exist
        // (the resampler is being destroyed / the error path unwinds).
        unsafe {
            if !self.context.is_null() {
                ffi::swr_free(&mut self.context);
            }
            if !self.output_buffer[0].is_null() {
                ffi::av_freep(ptr::from_mut(&mut self.output_buffer[0]).cast::<c_void>());
            }
        }
    }
}

impl Drop for SwresampleResampler {
    fn drop(&mut self) {
        self.destroy();
    }
}

/// A zero-initialized `AVChannelLayout` (the C's bzalloc'd struct starts
/// zeroed; `av_channel_layout_default` fills it in).
const fn zero_layout() -> ffi::AvChannelLayout {
    ffi::AvChannelLayout {
        order: 0,
        nb_channels: 0,
        u: ffi::AvChannelLayoutU { mask: 0 },
        opaque: ptr::null_mut(),
    }
}

/// The swresample-backed resampler factory — C
/// `audio_resampler_create(const struct resample_info *dst, const struct
/// resample_info *src)`, **destination-first** (the creation shape
/// P2-06.1 pins; both C call sites pass `(dst, src)`).
///
/// The new-API (>= 4.5.100) path of the pinned C, verbatim:
/// `av_channel_layout_default(&layout, get_audio_channels(speakers))` for
/// both ends, the `SPEAKERS_4POINT1` → `AV_CHANNEL_LAYOUT_4POINT1`
/// override on each side, `swr_alloc_set_opts2`, the mono-upmix
/// `swr_set_matrix` block (guard: input layout compares equal to
/// `AV_CHANNEL_LAYOUT_MONO` and `output_ch > 1`; failure non-fatal — C
/// DEBUG-logs only), then `swr_init` (failure → C
/// `audio_resampler_destroy` + NULL → here `Err(ResamplerError::Create)`
/// after freeing the context).
pub fn audio_resampler_create(
    dst: &ResampleInfo,
    src: &ResampleInfo,
) -> Result<Box<dyn Resampler>, ResamplerError> {
    // C: rs->input_freq / input_format / output_size = 0 / output_ch /
    // output_freq / output_format / output_planes — all from (src, dst).
    let input_freq = src.samples_per_sec;
    let input_format = convert_audio_format(src.format);
    let output_ch = get_audio_channels(dst.speakers);
    let output_freq = dst.samples_per_sec;
    let output_format = convert_audio_format(dst.format);
    let output_planes = if is_audio_planar(dst.format) {
        output_ch as usize
    } else {
        1
    };

    // C (new-API path):
    //   int nb_ch = get_audio_channels(src->speakers);
    //   av_channel_layout_default(&rs->input_ch_layout, nb_ch);
    //   av_channel_layout_default(&rs->output_ch_layout, rs->output_ch);
    //   if (src->speakers == SPEAKERS_4POINT1)
    //       rs->input_ch_layout = (AVChannelLayout)AV_CHANNEL_LAYOUT_4POINT1;
    //   if (dst->speakers == SPEAKERS_4POINT1)
    //       rs->output_ch_layout = (AVChannelLayout)AV_CHANNEL_LAYOUT_4POINT1;
    let mut input_ch_layout = zero_layout();
    let mut output_ch_layout = zero_layout();
    // SAFETY: both layouts are fully-initialized AVChannelLayout storage
    // (the C's bzalloc'd struct); nb_channels is 0..=8 — av_channel_layout_default
    // builds a NATIVE-order layout for these counts (no owned map; the
    // subsequent 4.1 override replaces the whole struct, as in C).
    unsafe {
        ffi::av_channel_layout_default(
            &mut input_ch_layout,
            get_audio_channels(src.speakers) as c_int,
        );
        ffi::av_channel_layout_default(&mut output_ch_layout, output_ch as c_int);
    }
    if src.speakers == SpeakerLayout::Point41 {
        input_ch_layout = ffi::AV_CHANNEL_LAYOUT_4POINT1;
    }
    if dst.speakers == SpeakerLayout::Point41 {
        output_ch_layout = ffi::AV_CHANNEL_LAYOUT_4POINT1;
    }

    let mut context: *mut c_void = ptr::null_mut();
    // SAFETY: `context` is valid out-storage; the two layouts are
    // initialized (NATIVE order, no owned map — swr_alloc_set_opts2 does
    // not take ownership of them); the sample formats are valid
    // AVSampleFormat values from convert_audio_format; the rates are the
    // u32 creation rates cast to int (C passes the uint32_t fields to the
    // same int parameters); log_offset 0 / log_ctx NULL, as C.
    unsafe {
        ffi::swr_alloc_set_opts2(
            &mut context,
            &output_ch_layout,
            output_format,
            dst.samples_per_sec as c_int,
            &input_ch_layout,
            input_format,
            src.samples_per_sec as c_int,
            0,
            ptr::null_mut(),
        )
    };
    // C checks only the pointer (`if (!rs->context)`), not the return
    // code — on error swr_alloc_set_opts2 frees the context and NULLs
    // *ps (header doc). Copied exactly.
    if context.is_null() {
        return Err(ResamplerError::Create);
    }

    // C mono-upmix block (new-API guard): input layout compares equal to
    // AV_CHANNEL_LAYOUT_MONO and output_ch > 1 → swr_set_matrix with row
    // output_ch - 1 of the 8×8 table, stride 1. Failure is non-fatal
    // (C DEBUG log only — the resampler keeps swresample's default upmix).
    // SAFETY: `context` is a live SwrContext; `MONO_UPMIX_MATRIX` is a
    // static 'static table — the row pointer stays valid for the call;
    // stride 1, as C. swr_set_matrix copies the coefficients.
    let is_mono_input =
        unsafe { ffi::av_channel_layout_compare(&input_ch_layout, &ffi::AV_CHANNEL_LAYOUT_MONO) };
    if is_mono_input == 0 && output_ch > 1 {
        let row = &MONO_UPMIX_MATRIX[output_ch as usize - 1][..];
        // SAFETY: see above — failure ignored exactly as C does.
        let _ = unsafe { ffi::swr_set_matrix(context, row.as_ptr(), 1) };
    }

    // C: errcode = swr_init(rs->context); if (errcode != 0) →
    // audio_resampler_destroy(rs) (swr_free + bfree) → NULL.
    // SAFETY: `context` is a live SwrContext (just allocated).
    if unsafe { ffi::swr_init(context) } != 0 {
        // SAFETY: error path — free the context exactly as C's
        // audio_resampler_destroy does (the output buffer was never
        // allocated; output_buffer[0] is NULL).
        unsafe { ffi::swr_free(&mut context) };
        return Err(ResamplerError::Create);
    }

    Ok(Box::new(SwresampleResampler {
        src_info: *src,
        context,
        input_freq,
        input_format,
        output_buffer: [ptr::null_mut(); MAX_AV_PLANES],
        output_format,
        output_size: 0,
        output_ch,
        output_freq,
        output_planes,
        input_ch_layout,
        output_ch_layout,
    }))
}

impl Resampler for SwresampleResampler {
    /// C `audio_resampler_resample` — the ts-offset arithmetic and
    /// buffer-growth logic, verbatim:
    ///
    /// ```c
    /// int64_t delay = swr_get_delay(context, rs->input_freq);
    /// int estimated = (int)av_rescale_rnd(delay + (int64_t)in_frames,
    ///                                     (int64_t)rs->output_freq,
    ///                                     (int64_t)rs->input_freq,
    ///                                     AV_ROUND_UP);
    /// *ts_offset = (uint64_t)swr_get_delay(context, 1000000000);
    /// if (estimated > rs->output_size) { ...av_samples_alloc... }
    /// ret = swr_convert(context, rs->output_buffer, rs->output_size,
    ///                   (const uint8_t **)input, in_frames);
    /// ```
    ///
    /// The C writes `*ts_offset` **before** `swr_convert` (a failed call
    /// has already written it — the module docs of
    /// [`ResamplerError::Convert`](crate::resampler::ResamplerError) note
    /// the divergence); this port returns neither out-param on
    /// `Err(Convert)`, per the P2-06.1 contract.
    fn resample(
        &mut self,
        input: &[&[u8]],
        in_frames: u32,
    ) -> Result<ResampleOutcome<'_>, ResamplerError> {
        // SAFETY: `self.context` is a live, initialized SwrContext (the
        // factory ran swr_init); the base is the creation-time input
        // rate, exactly as C.
        let delay = unsafe { ffi::swr_get_delay(self.context, self.input_freq as i64) };
        // SAFETY: `self.context` is live (swr_init ran at creation);
        // `delay` is the i64 the call above returned; the rescale
        // arguments and AV_ROUND_UP are the C's, verbatim.
        let estimated = unsafe {
            ffi::av_rescale_rnd(
                delay + i64::from(in_frames),
                i64::from(self.output_freq),
                i64::from(self.input_freq),
                ffi::AV_ROUND_UP,
            )
        };
        // SAFETY: `self.context` is live; the 1e9 timebase is the C's
        // constant (the ts_offset in nanoseconds).
        let ts_offset = unsafe { ffi::swr_get_delay(self.context, 1_000_000_000) } as u64;

        // C: resize the buffer if bigger (int comparison; av_samples_alloc
        // with linesize NULL, align 0 — the return value is NOT checked in
        // C; a failure leaves the buffer as-is and swr_convert below
        // fails, exactly as C).
        if estimated > i64::from(self.output_size) {
            // SAFETY: `self.output_buffer[0]` is NULL or points to memory
            // allocated by av_samples_alloc (owned solely by this
            // resampler); av_freep frees and NULLs it. `output_buffer` is
            // valid [MAX_AV_PLANES] storage for av_samples_alloc's plane
            // pointers; nb_channels/nb_samples/format are the creation
            // geometry (C passes the same values).
            unsafe {
                if !self.output_buffer[0].is_null() {
                    ffi::av_freep(ptr::from_mut(&mut self.output_buffer[0]).cast::<c_void>());
                }
                let _ = ffi::av_samples_alloc(
                    self.output_buffer.as_mut_ptr(),
                    ptr::null_mut(),
                    self.output_ch as c_int,
                    estimated as c_int,
                    self.output_format,
                    0,
                );
            }
            self.output_size = estimated as c_int;
        }

        // Stack-array input plane pointers — the phase-2 RT rule (no
        // allocation on the hot path; the C hot path allocates nothing
        // per call either — its only allocation is av_samples_alloc on
        // buffer growth, above). The plane count is compile-time bounded:
        // C's `input` is `const uint8_t *const input[]` backed by the
        // caller's `const uint8_t *data[MAX_AV_PLANES]` (obs.h
        // `obs_source_audio`), and the trait contract bounds it by
        // `get_audio_planes(src.format, src.speakers)` ≤ MAX_AV_PLANES;
        // the guard makes the bound explicit (a longer slice violates the
        // contract — there is no C behaviour to mirror, so the closest
        // conversion error is reported rather than overflowing the stack
        // array).
        if input.len() > MAX_AV_PLANES {
            return Err(ResamplerError::Convert);
        }
        let mut in_ptrs: [*const u8; MAX_AV_PLANES] = [ptr::null(); MAX_AV_PLANES];
        for (slot, &plane) in in_ptrs.iter_mut().zip(input) {
            *slot = plane.as_ptr();
        }
        // SAFETY: `self.context` is live; `out` is the [MAX_AV_PLANES]
        // plane-pointer array (capacity output_size frames per channel —
        // swr_convert writes at most out_count frames); `in` is the stack
        // copy of the caller's input-plane pointers (input.len() ≤
        // MAX_AV_PLANES, the same pointers in the same order, valid for
        // the call); the counts are the creation geometry cast to int, as C.
        let ret = unsafe {
            ffi::swr_convert(
                self.context,
                self.output_buffer.as_mut_ptr(),
                self.output_size,
                in_ptrs.as_ptr(),
                in_frames as c_int,
            )
        };
        if ret < 0 {
            return Err(ResamplerError::Convert);
        }
        let frames = ret as u32;

        // The C hands back raw plane pointers (no lengths); the Rust
        // contract (P2-06.1) requires slices — length = frames × bytes
        // per sample of the *destination* format (the allocated
        // geometry), × output_ch for the single interleaved plane.
        let bpc = get_audio_bytes_per_channel_of_fmt(self.output_format);
        let planar = is_planar_format(self.output_format);
        let mut planes: [&[u8]; MAX_AV_PLANES] = [&[]; MAX_AV_PLANES];
        // SAFETY: `self.output_buffer[i]` for i < output_planes points to
        // av_samples_alloc'd storage with at least frames × bpc (planar)
        // or frames × output_ch × bpc (interleaved) bytes — swr_convert
        // returned `frames` ≤ output_size, the allocated capacity. The
        // slices borrow from the resampler (valid until the next resample
        // call or drop — the C contract).
        unsafe {
            for (i, slot) in planes.iter_mut().enumerate().take(self.output_planes) {
                let len = if planar {
                    frames as usize * bpc
                } else if i == 0 {
                    frames as usize * self.output_ch as usize * bpc
                } else {
                    0
                };
                if len > 0 {
                    *slot = std::slice::from_raw_parts(self.output_buffer[i], len);
                }
            }
        }

        Ok(ResampleOutcome {
            planes,
            frames,
            ts_offset,
        })
    }

    fn sample_info(&self) -> ResampleInfo {
        self.src_info
    }
}

/// Planar check on the **AV** sample format (the C's `is_audio_planar`
/// answers for the OBS format; the buffer geometry keys on the mapped
/// AV format — the `P` suffix is exactly the planar flag).
fn is_planar_format(fmt: c_int) -> bool {
    matches!(
        fmt,
        ffi::AV_SAMPLE_FMT_U8P
            | ffi::AV_SAMPLE_FMT_S16P
            | ffi::AV_SAMPLE_FMT_S32P
            | ffi::AV_SAMPLE_FMT_FLTP
    )
}

/// Bytes per sample of an AV sample format (the C derives the output
/// buffer geometry from the same values via av_samples_alloc).
fn get_audio_bytes_per_channel_of_fmt(fmt: c_int) -> usize {
    match fmt {
        ffi::AV_SAMPLE_FMT_U8 | ffi::AV_SAMPLE_FMT_U8P => 1,
        ffi::AV_SAMPLE_FMT_S16 | ffi::AV_SAMPLE_FMT_S16P => 2,
        ffi::AV_SAMPLE_FMT_S32
        | ffi::AV_SAMPLE_FMT_S32P
        | ffi::AV_SAMPLE_FMT_FLT
        | ffi::AV_SAMPLE_FMT_FLTP => 4,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The format mapping is the C table verbatim (P2-06.1 module docs —
    /// the output bytes depend on it).
    #[test]
    fn convert_audio_format_matches_the_c_table() {
        assert_eq!(convert_audio_format(AudioFormat::Unknown), 1); // S16
        assert_eq!(convert_audio_format(AudioFormat::U8Bit), 0); // U8
        assert_eq!(convert_audio_format(AudioFormat::Bit16), 1); // S16
        assert_eq!(convert_audio_format(AudioFormat::Bit32), 2); // S32
        assert_eq!(convert_audio_format(AudioFormat::Float), 3); // FLT
        assert_eq!(convert_audio_format(AudioFormat::U8BitPlanar), 5); // U8P
        assert_eq!(convert_audio_format(AudioFormat::Bit16Planar), 6); // S16P
        assert_eq!(convert_audio_format(AudioFormat::Bit32Planar), 7); // S32P
        assert_eq!(convert_audio_format(AudioFormat::FloatPlanar), 8); // FLTP
    }

    /// The planar/bytes-per-sample helpers key on the mapped AV format.
    #[test]
    fn plane_geometry_helpers() {
        assert!(!is_planar_format(ffi::AV_SAMPLE_FMT_S16));
        assert!(is_planar_format(ffi::AV_SAMPLE_FMT_S16P));
        assert_eq!(get_audio_bytes_per_channel_of_fmt(ffi::AV_SAMPLE_FMT_U8), 1);
        assert_eq!(
            get_audio_bytes_per_channel_of_fmt(ffi::AV_SAMPLE_FMT_S16),
            2
        );
        assert_eq!(
            get_audio_bytes_per_channel_of_fmt(ffi::AV_SAMPLE_FMT_S32),
            4
        );
        assert_eq!(
            get_audio_bytes_per_channel_of_fmt(ffi::AV_SAMPLE_FMT_FLT),
            4
        );
        assert_eq!(
            get_audio_bytes_per_channel_of_fmt(ffi::AV_SAMPLE_FMT_FLTP),
            4
        );
    }
}
