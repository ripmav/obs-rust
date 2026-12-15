//! Format enums, header constants and struct-layout mirrors (P2-01.1).
//!
//! Ported verbatim from the pinned OBS 33.0.1 checkout:
//! `libobs/media-io/video-io.h` (enum `video_format`, `video_trc`,
//! `video_colorspace`, `video_range_type`, `video_scale_type`, the
//! `VIDEO_OUTPUT_*` constants, `struct video_data`, `struct video_scale_info`)
//! and `libobs/media-io/audio-io.h` (enum `audio_format`, `speaker_layout`,
//! the `AUDIO_OUTPUT_*` and `MAX_*` constants, `struct audio_data`,
//! `struct audio_output_data`, `struct audio_convert_info`),
//! `libobs/media-io/audio-resampler.h` (`struct resample_info`, P2-06.1)
//! plus `libobs/media-io/media-io-defs.h` (`MAX_AV_PLANES`).
//!
//! Pitfalls pinned here: `SPEAKERS_7POINT1` is **8**, not 7 (there is no
//! 7.1-with-7-channels value); `VIDEO_FORMAT_R10L` is the last format, 25.
//!
//! Layout: C enums are `int` (4 bytes on LP64); the `#[repr(C)]` struct
//! mirrors below are asserted against the conformance vector
//! `mediaconv/01-enums-layouts` (`sizeof`/`offsetof`, LP64) — except
//! `video_frame`/`media_frames_per_second` (their own subtasks) and
//! `resample_info` (P2-06.1 — the dump example does not emit it yet, so
//! it is covered by the Rust const assertions below alone). The name
//! functions (`format_is_yuv`, `get_video_format_name`, `resolve_video_range`,
//! …) are deliberately NOT ported — they belong to later subtasks.

use std::mem::{offset_of, size_of};

/// C `enum video_format` (video-io.h): 26 values, `NONE` = 0 … `R10L` = 25.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoFormat {
    None = 0,
    /// Planar 4:2:0, three-plane.
    I420 = 1,
    /// Planar 4:2:0, two-plane (luma + packed chroma).
    Nv12 = 2,
    Yvyu = 3,
    Yuy2 = 4,
    Uyvy = 5,
    Rgba = 6,
    Bgra = 7,
    Bgrx = 8,
    /// Grayscale.
    Y800 = 9,
    I444 = 10,
    Bgr3 = 11,
    I422 = 12,
    I40a = 13,
    I42a = 14,
    Yuva = 15,
    Ayuv = 16,
    I010 = 17,
    P010 = 18,
    I210 = 19,
    I412 = 20,
    Ya2l = 21,
    P216 = 22,
    P416 = 23,
    V210 = 24,
    R10l = 25,
}

/// C `enum video_trc` (video-io.h).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoTrc {
    Default = 0,
    Srgb = 1,
    Pq = 2,
    Hlg = 3,
}

/// C `enum video_colorspace` (video-io.h).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoColorspace {
    Default = 0,
    Cs601 = 1,
    Cs709 = 2,
    Srgb = 3,
    Cs2100Pq = 4,
    Cs2100Hlg = 5,
}

/// C `enum video_range_type` (video-io.h).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoRangeType {
    Default = 0,
    Partial = 1,
    Full = 2,
}

/// C `enum video_scale_type` (video-io.h).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoScaleType {
    Default = 0,
    Point = 1,
    FastBilinear = 2,
    Bilinear = 3,
    Bicubic = 4,
}

/// C `enum audio_format` (audio-io.h).
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioFormat {
    Unknown = 0,
    U8Bit = 1,
    Bit16 = 2,
    Bit32 = 3,
    Float = 4,
    U8BitPlanar = 5,
    Bit16Planar = 6,
    Bit32Planar = 7,
    FloatPlanar = 8,
}

/// C `enum speaker_layout` (audio-io.h). Pitfall: `Point71` is **8** — the
/// enum skips 7, there is no 7-channel layout.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpeakerLayout {
    Unknown = 0,
    Mono = 1,
    Stereo = 2,
    Point21 = 3,
    Point40 = 4,
    Point41 = 5,
    Point51 = 6,
    Point71 = 8,
}

// ---------------------------------------------------------------- constants

/// C `MAX_AV_PLANES` (media-io-defs.h).
pub const MAX_AV_PLANES: usize = 8;
/// C `MAX_AUDIO_MIXES` (audio-io.h).
pub const MAX_AUDIO_MIXES: usize = 6;
/// C `MAX_AUDIO_CHANNELS` (audio-io.h).
pub const MAX_AUDIO_CHANNELS: usize = 8;
/// C `MAX_DEVICE_INPUT_CHANNELS` (audio-io.h).
pub const MAX_DEVICE_INPUT_CHANNELS: usize = 64;
/// C `AUDIO_OUTPUT_FRAMES` (audio-io.h).
pub const AUDIO_OUTPUT_FRAMES: usize = 1024;
/// C `TOTAL_AUDIO_SIZE` (audio-io.h):
/// `MAX_AUDIO_MIXES * MAX_AUDIO_CHANNELS * AUDIO_OUTPUT_FRAMES * sizeof(float)`.
pub const TOTAL_AUDIO_SIZE: usize = 196_608;

/// C `VIDEO_OUTPUT_SUCCESS` (video-io.h).
pub const VIDEO_OUTPUT_SUCCESS: i32 = 0;
/// C `VIDEO_OUTPUT_INVALIDPARAM` (video-io.h).
pub const VIDEO_OUTPUT_INVALIDPARAM: i32 = -1;
/// C `VIDEO_OUTPUT_FAIL` (video-io.h).
pub const VIDEO_OUTPUT_FAIL: i32 = -2;

/// C `AUDIO_OUTPUT_SUCCESS` (audio-io.h).
pub const AUDIO_OUTPUT_SUCCESS: i32 = 0;
/// C `AUDIO_OUTPUT_INVALIDPARAM` (audio-io.h).
pub const AUDIO_OUTPUT_INVALIDPARAM: i32 = -1;
/// C `AUDIO_OUTPUT_FAIL` (audio-io.h).
pub const AUDIO_OUTPUT_FAIL: i32 = -2;

// ------------------------------------------------- C-name tables (header order)
//
// The C enumerator names in header order. Used by the header cross-check test
// (`tests/enums_header.rs`) and the mediaconv dump example; not part of the
// C API.

/// C `enum video_format` names, header order (26 entries).
pub const VIDEO_FORMAT_ENUMS: &[(&str, VideoFormat)] = &[
    ("VIDEO_FORMAT_NONE", VideoFormat::None),
    ("VIDEO_FORMAT_I420", VideoFormat::I420),
    ("VIDEO_FORMAT_NV12", VideoFormat::Nv12),
    ("VIDEO_FORMAT_YVYU", VideoFormat::Yvyu),
    ("VIDEO_FORMAT_YUY2", VideoFormat::Yuy2),
    ("VIDEO_FORMAT_UYVY", VideoFormat::Uyvy),
    ("VIDEO_FORMAT_RGBA", VideoFormat::Rgba),
    ("VIDEO_FORMAT_BGRA", VideoFormat::Bgra),
    ("VIDEO_FORMAT_BGRX", VideoFormat::Bgrx),
    ("VIDEO_FORMAT_Y800", VideoFormat::Y800),
    ("VIDEO_FORMAT_I444", VideoFormat::I444),
    ("VIDEO_FORMAT_BGR3", VideoFormat::Bgr3),
    ("VIDEO_FORMAT_I422", VideoFormat::I422),
    ("VIDEO_FORMAT_I40A", VideoFormat::I40a),
    ("VIDEO_FORMAT_I42A", VideoFormat::I42a),
    ("VIDEO_FORMAT_YUVA", VideoFormat::Yuva),
    ("VIDEO_FORMAT_AYUV", VideoFormat::Ayuv),
    ("VIDEO_FORMAT_I010", VideoFormat::I010),
    ("VIDEO_FORMAT_P010", VideoFormat::P010),
    ("VIDEO_FORMAT_I210", VideoFormat::I210),
    ("VIDEO_FORMAT_I412", VideoFormat::I412),
    ("VIDEO_FORMAT_YA2L", VideoFormat::Ya2l),
    ("VIDEO_FORMAT_P216", VideoFormat::P216),
    ("VIDEO_FORMAT_P416", VideoFormat::P416),
    ("VIDEO_FORMAT_V210", VideoFormat::V210),
    ("VIDEO_FORMAT_R10L", VideoFormat::R10l),
];

/// C `enum video_trc` names, header order.
pub const VIDEO_TRC_ENUMS: &[(&str, VideoTrc)] = &[
    ("VIDEO_TRC_DEFAULT", VideoTrc::Default),
    ("VIDEO_TRC_SRGB", VideoTrc::Srgb),
    ("VIDEO_TRC_PQ", VideoTrc::Pq),
    ("VIDEO_TRC_HLG", VideoTrc::Hlg),
];

/// C `enum video_colorspace` names, header order.
pub const VIDEO_COLORSPACE_ENUMS: &[(&str, VideoColorspace)] = &[
    ("VIDEO_CS_DEFAULT", VideoColorspace::Default),
    ("VIDEO_CS_601", VideoColorspace::Cs601),
    ("VIDEO_CS_709", VideoColorspace::Cs709),
    ("VIDEO_CS_SRGB", VideoColorspace::Srgb),
    ("VIDEO_CS_2100_PQ", VideoColorspace::Cs2100Pq),
    ("VIDEO_CS_2100_HLG", VideoColorspace::Cs2100Hlg),
];

/// C `enum video_range_type` names, header order.
pub const VIDEO_RANGE_TYPE_ENUMS: &[(&str, VideoRangeType)] = &[
    ("VIDEO_RANGE_DEFAULT", VideoRangeType::Default),
    ("VIDEO_RANGE_PARTIAL", VideoRangeType::Partial),
    ("VIDEO_RANGE_FULL", VideoRangeType::Full),
];

/// C `enum video_scale_type` names, header order.
pub const VIDEO_SCALE_TYPE_ENUMS: &[(&str, VideoScaleType)] = &[
    ("VIDEO_SCALE_DEFAULT", VideoScaleType::Default),
    ("VIDEO_SCALE_POINT", VideoScaleType::Point),
    ("VIDEO_SCALE_FAST_BILINEAR", VideoScaleType::FastBilinear),
    ("VIDEO_SCALE_BILINEAR", VideoScaleType::Bilinear),
    ("VIDEO_SCALE_BICUBIC", VideoScaleType::Bicubic),
];

/// C `enum audio_format` names, header order.
pub const AUDIO_FORMAT_ENUMS: &[(&str, AudioFormat)] = &[
    ("AUDIO_FORMAT_UNKNOWN", AudioFormat::Unknown),
    ("AUDIO_FORMAT_U8BIT", AudioFormat::U8Bit),
    ("AUDIO_FORMAT_16BIT", AudioFormat::Bit16),
    ("AUDIO_FORMAT_32BIT", AudioFormat::Bit32),
    ("AUDIO_FORMAT_FLOAT", AudioFormat::Float),
    ("AUDIO_FORMAT_U8BIT_PLANAR", AudioFormat::U8BitPlanar),
    ("AUDIO_FORMAT_16BIT_PLANAR", AudioFormat::Bit16Planar),
    ("AUDIO_FORMAT_32BIT_PLANAR", AudioFormat::Bit32Planar),
    ("AUDIO_FORMAT_FLOAT_PLANAR", AudioFormat::FloatPlanar),
];

/// C `enum speaker_layout` names, header order (`SPEAKERS_7POINT1` = 8).
pub const SPEAKER_LAYOUT_ENUMS: &[(&str, SpeakerLayout)] = &[
    ("SPEAKERS_UNKNOWN", SpeakerLayout::Unknown),
    ("SPEAKERS_MONO", SpeakerLayout::Mono),
    ("SPEAKERS_STEREO", SpeakerLayout::Stereo),
    ("SPEAKERS_2POINT1", SpeakerLayout::Point21),
    ("SPEAKERS_4POINT0", SpeakerLayout::Point40),
    ("SPEAKERS_4POINT1", SpeakerLayout::Point41),
    ("SPEAKERS_5POINT1", SpeakerLayout::Point51),
    ("SPEAKERS_7POINT1", SpeakerLayout::Point71),
];

// ---------------------------------------------------------------- TryFrom<i32>

macro_rules! try_from_i32 {
    ($ty:ty, $($disc:expr => $variant:ident),+ $(,)?) => {
        impl TryFrom<i32> for $ty {
            type Error = ();

            fn try_from(value: i32) -> Result<Self, ()> {
                match value {
                    $($disc => Ok(Self::$variant),)+
                    _ => Err(()),
                }
            }
        }
    };
}

try_from_i32!(VideoFormat, 0 => None, 1 => I420, 2 => Nv12, 3 => Yvyu, 4 => Yuy2, 5 => Uyvy, 6 => Rgba, 7 => Bgra, 8 => Bgrx, 9 => Y800, 10 => I444, 11 => Bgr3, 12 => I422, 13 => I40a, 14 => I42a, 15 => Yuva, 16 => Ayuv, 17 => I010, 18 => P010, 19 => I210, 20 => I412, 21 => Ya2l, 22 => P216, 23 => P416, 24 => V210, 25 => R10l);
try_from_i32!(VideoTrc, 0 => Default, 1 => Srgb, 2 => Pq, 3 => Hlg);
try_from_i32!(VideoColorspace, 0 => Default, 1 => Cs601, 2 => Cs709, 3 => Srgb, 4 => Cs2100Pq, 5 => Cs2100Hlg);
try_from_i32!(VideoRangeType, 0 => Default, 1 => Partial, 2 => Full);
try_from_i32!(VideoScaleType, 0 => Default, 1 => Point, 2 => FastBilinear, 3 => Bilinear, 4 => Bicubic);
try_from_i32!(AudioFormat, 0 => Unknown, 1 => U8Bit, 2 => Bit16, 3 => Bit32, 4 => Float, 5 => U8BitPlanar, 6 => Bit16Planar, 7 => Bit32Planar, 8 => FloatPlanar);
try_from_i32!(SpeakerLayout, 0 => Unknown, 1 => Mono, 2 => Stereo, 3 => Point21, 4 => Point40, 5 => Point41, 6 => Point51, 8 => Point71);

// ------------------------------------------------------- struct layout mirrors

/// C `struct video_data` (video-io.h).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VideoData {
    pub data: [*const u8; MAX_AV_PLANES],
    pub linesize: [u32; MAX_AV_PLANES],
    pub timestamp: u64,
}

/// C `struct audio_data` (audio-io.h): the per-input delivery buffer —
/// `data[p]` are the plane pointers C hands the output callback
/// (`uint8_t *data[MAX_AV_PLANES]`, **writable**: the C contract lets the
/// callback read *and write* the mix/resampler storage through them; NULL
/// at or beyond the plane count, R86), `frames` and `timestamp` (R83/R84).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AudioData {
    pub data: [*mut u8; MAX_AV_PLANES],
    pub frames: u32,
    pub timestamp: u64,
}

/// C `struct audio_output_data` (audio-io.h): one mix's plane pointers for
/// the input callback — `float *data[MAX_AUDIO_CHANNELS]` in C
/// (**writable**: the callback writes the tick's samples through them —
/// the avio runner's `afeed` does; NULL at or beyond the plane count,
/// R86).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AudioOutputData {
    pub data: [*mut f32; MAX_AUDIO_CHANNELS],
}

/// C `struct video_scale_info` (video-io.h).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VideoScaleInfo {
    pub format: VideoFormat,
    pub width: u32,
    pub height: u32,
    pub range: VideoRangeType,
    pub colorspace: VideoColorspace,
}

/// C `struct audio_convert_info` (audio-io.h).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AudioConvertInfo {
    pub samples_per_sec: u32,
    pub format: AudioFormat,
    pub speakers: SpeakerLayout,
    pub allow_clipping: bool,
}

/// C `struct resample_info` (audio-resampler.h) — the resampler
/// creation-argument shape (`audio_resampler_create(dst, src)`, P2-06.1;
/// see [`crate::resampler`]).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ResampleInfo {
    pub samples_per_sec: u32,
    pub format: AudioFormat,
    pub speakers: SpeakerLayout,
}

// LP64 layout assertions (conformance vector `mediaconv/01-enums-layouts`;
// C enums are `int` = 4 bytes). `video_frame` and `media_frames_per_second`
// are asserted by their own subtasks (P2-03 and the frame-rate port);
// `ResampleInfo` (P2-06.1) is NOT in that vector — the dump example does
// not emit it — so its assertions below rest on the C struct definition
// (audio-resampler.h: `uint32_t` + two `int` enums) alone.
const _: () = {
    assert!(size_of::<VideoFormat>() == 4);
    assert!(size_of::<VideoTrc>() == 4);
    assert!(size_of::<VideoColorspace>() == 4);
    assert!(size_of::<VideoRangeType>() == 4);
    assert!(size_of::<VideoScaleType>() == 4);
    assert!(size_of::<AudioFormat>() == 4);
    assert!(size_of::<SpeakerLayout>() == 4);

    assert!(size_of::<VideoData>() == 104);
    assert!(offset_of!(VideoData, data) == 0);
    assert!(offset_of!(VideoData, linesize) == 64);
    assert!(offset_of!(VideoData, timestamp) == 96);

    assert!(size_of::<AudioData>() == 80);
    assert!(offset_of!(AudioData, data) == 0);
    assert!(offset_of!(AudioData, frames) == 64);
    assert!(offset_of!(AudioData, timestamp) == 72);

    assert!(size_of::<AudioOutputData>() == 64);

    assert!(size_of::<VideoScaleInfo>() == 20);
    assert!(offset_of!(VideoScaleInfo, format) == 0);
    assert!(offset_of!(VideoScaleInfo, width) == 4);
    assert!(offset_of!(VideoScaleInfo, height) == 8);
    assert!(offset_of!(VideoScaleInfo, range) == 12);
    assert!(offset_of!(VideoScaleInfo, colorspace) == 16);

    assert!(size_of::<AudioConvertInfo>() == 16);
    assert!(offset_of!(AudioConvertInfo, samples_per_sec) == 0);
    assert!(offset_of!(AudioConvertInfo, format) == 4);
    assert!(offset_of!(AudioConvertInfo, speakers) == 8);
    assert!(offset_of!(AudioConvertInfo, allow_clipping) == 12);

    assert!(size_of::<ResampleInfo>() == 12);
    assert!(offset_of!(ResampleInfo, samples_per_sec) == 0);
    assert!(offset_of!(ResampleInfo, format) == 4);
    assert!(offset_of!(ResampleInfo, speakers) == 8);
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Every table entry round-trips through `TryFrom<i32>`; the numeric
    /// values themselves are pinned by `tests/enums_header.rs` (generated
    /// from the pinned headers) and the pitfall/length checks below.
    #[test]
    fn tables_round_trip() {
        for (name, v) in VIDEO_FORMAT_ENUMS {
            assert_eq!(VideoFormat::try_from(*v as i32), Ok(*v), "{name}");
        }
        for (name, v) in VIDEO_TRC_ENUMS {
            assert_eq!(VideoTrc::try_from(*v as i32), Ok(*v), "{name}");
        }
        for (name, v) in VIDEO_COLORSPACE_ENUMS {
            assert_eq!(VideoColorspace::try_from(*v as i32), Ok(*v), "{name}");
        }
        for (name, v) in VIDEO_RANGE_TYPE_ENUMS {
            assert_eq!(VideoRangeType::try_from(*v as i32), Ok(*v), "{name}");
        }
        for (name, v) in VIDEO_SCALE_TYPE_ENUMS {
            assert_eq!(VideoScaleType::try_from(*v as i32), Ok(*v), "{name}");
        }
        for (name, v) in AUDIO_FORMAT_ENUMS {
            assert_eq!(AudioFormat::try_from(*v as i32), Ok(*v), "{name}");
        }
        for (name, v) in SPEAKER_LAYOUT_ENUMS {
            assert_eq!(SpeakerLayout::try_from(*v as i32), Ok(*v), "{name}");
        }
    }

    /// Pitfall pins: the speaker enum skips 7, the video format ends at 25.
    #[test]
    fn pitfall_values() {
        assert_eq!(SpeakerLayout::Point71 as i32, 8);
        assert_eq!(SpeakerLayout::Point51 as i32, 6);
        assert!(SpeakerLayout::try_from(7).is_err());
        assert!(SpeakerLayout::try_from(9).is_err());
        assert_eq!(VideoFormat::R10l as i32, 25);
        assert_eq!(VIDEO_FORMAT_ENUMS.len(), 26);
        assert!(VideoFormat::try_from(26).is_err());
        assert!(VideoFormat::try_from(-1).is_err());
    }

    #[test]
    fn constants() {
        assert_eq!(MAX_AV_PLANES, 8);
        assert_eq!(MAX_AUDIO_MIXES, 6);
        assert_eq!(MAX_AUDIO_CHANNELS, 8);
        assert_eq!(MAX_DEVICE_INPUT_CHANNELS, 64);
        assert_eq!(AUDIO_OUTPUT_FRAMES, 1024);
        assert_eq!(TOTAL_AUDIO_SIZE, 6 * 8 * 1024 * 4);
        assert_eq!(VIDEO_OUTPUT_SUCCESS, 0);
        assert_eq!(VIDEO_OUTPUT_INVALIDPARAM, -1);
        assert_eq!(VIDEO_OUTPUT_FAIL, -2);
        assert_eq!(AUDIO_OUTPUT_SUCCESS, 0);
        assert_eq!(AUDIO_OUTPUT_INVALIDPARAM, -1);
        assert_eq!(AUDIO_OUTPUT_FAIL, -2);
    }
}
