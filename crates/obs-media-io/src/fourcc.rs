//! `video_format_from_fourcc` (P2-01.3).
//!
//! Ported verbatim from the pinned OBS 33.0.1 checkout
//! `libobs/media-io/video-fourcc.c` (S-013 R06). The fourcc is the
//! little-endian packing of four characters — the first character in the
//! lowest byte (`MAKE_FOURCC(a, b, c, d)` = `d << 24 | c << 16 | b << 8 | a`).
//!
//! Pitfall Q-7: `VYUY` maps to YUY2, plus several Apple/ffmpeg aliases
//! (`HDYC`, `YUNV`, `yuv2`, `yuvs`, …); the match is **case sensitive**
//! (`uyvy` is not `UYVY`). Unknown codes map to [`VideoFormat::None`].
//!
//! C has no format→fourcc direction; none is added here.

use crate::enums::VideoFormat;

/// C `MAKE_FOURCC(a, b, c, d)` (video-fourcc.c): little-endian packing,
/// first character in the lowest byte.
#[must_use]
pub const fn make_fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
    (d as u32) << 24 | (c as u32) << 16 | (b as u32) << 8 | a as u32
}

/// C `video_format_from_fourcc` (video-fourcc.c): the switch arm for arm,
/// case sensitive; unknown → [`VideoFormat::None`].
// The C switch's `MAKE_FOURCC` values as consts (function calls are not
// allowed in match patterns; const patterns are).
const C_UYVY: u32 = make_fourcc(b'U', b'Y', b'V', b'Y');
const C_HDYC: u32 = make_fourcc(b'H', b'D', b'Y', b'C');
const C_UYNV: u32 = make_fourcc(b'U', b'Y', b'N', b'V');
const C_UYNY: u32 = make_fourcc(b'U', b'Y', b'N', b'Y');
const C_UYV1: u32 = make_fourcc(b'u', b'y', b'v', b'1');
const C_2VUY: u32 = make_fourcc(b'2', b'v', b'u', b'y');
const C_2VUY_V: u32 = make_fourcc(b'2', b'V', b'u', b'y');
const C_YUY2: u32 = make_fourcc(b'Y', b'U', b'Y', b'2');
const C_Y422: u32 = make_fourcc(b'Y', b'4', b'2', b'2');
const C_V422: u32 = make_fourcc(b'V', b'4', b'2', b'2');
const C_VYUY: u32 = make_fourcc(b'V', b'Y', b'U', b'Y');
const C_YUNV: u32 = make_fourcc(b'Y', b'U', b'N', b'V');
const C_YUV2: u32 = make_fourcc(b'y', b'u', b'v', b'2');
const C_YUVS: u32 = make_fourcc(b'y', b'u', b'v', b's');
const C_YVYU: u32 = make_fourcc(b'Y', b'V', b'Y', b'U');
const C_Y800: u32 = make_fourcc(b'Y', b'8', b'0', b'0');

#[must_use]
pub fn video_format_from_fourcc(fourcc: u32) -> VideoFormat {
    match fourcc {
        // UYVY family
        C_UYVY | C_HDYC | C_UYNV | C_UYNY | C_UYV1 | C_2VUY | C_2VUY_V => VideoFormat::Uyvy,
        // YUY2 family (note VYUY — Q-7)
        C_YUY2 | C_Y422 | C_V422 | C_VYUY | C_YUNV | C_YUV2 | C_YUVS => VideoFormat::Yuy2,
        C_YVYU => VideoFormat::Yvyu,
        C_Y800 => VideoFormat::Y800,
        _ => VideoFormat::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `MAKE_FOURCC` alias of the C switch (video-fourcc.c), the
    /// mapped format, and the unmapped probes of conformance vector
    /// `mediaconv/03-fourcc` (case sensitivity, unknown codes, raw values).
    #[test]
    fn fourcc_aliases_and_unknowns() {
        let mapped = [
            // (fourcc string, expected format) — first char = lowest byte
            ("UYVY", VideoFormat::Uyvy),
            ("HDYC", VideoFormat::Uyvy),
            ("UYNV", VideoFormat::Uyvy),
            ("UYNY", VideoFormat::Uyvy),
            ("uyv1", VideoFormat::Uyvy),
            ("2vuy", VideoFormat::Uyvy),
            ("2Vuy", VideoFormat::Uyvy),
            ("YUY2", VideoFormat::Yuy2),
            ("Y422", VideoFormat::Yuy2),
            ("V422", VideoFormat::Yuy2),
            ("VYUY", VideoFormat::Yuy2), // Q-7: VYUY is YUY2, not YVYU
            ("YUNV", VideoFormat::Yuy2),
            ("yuv2", VideoFormat::Yuy2),
            ("yuvs", VideoFormat::Yuy2),
            ("YVYU", VideoFormat::Yvyu),
            ("Y800", VideoFormat::Y800),
        ];
        for (code, want) in mapped {
            let bytes = code.as_bytes();
            let v = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            assert_eq!(video_format_from_fourcc(v), want, "{code}");
        }

        // Unmapped (vector 03): case matters; planar/RGB codes unknown.
        let unmapped = [
            "I420", "NV12", "YV12", "BGRA", "RGBA", "Y8  ", "uyvy", "yuy2", "Y16 ", "yvyu", "HDYc",
            "UYVz",
        ];
        for code in unmapped {
            let bytes = code.as_bytes();
            let v = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            assert_eq!(video_format_from_fourcc(v), VideoFormat::None, "{code}");
        }

        // Raw numeric probes (vector 03).
        assert_eq!(video_format_from_fourcc(0x0000_0000), VideoFormat::None);
        assert_eq!(video_format_from_fourcc(0xffff_ffff), VideoFormat::None);
        assert_eq!(video_format_from_fourcc(0x5956_5955), VideoFormat::Uyvy); // UYVY
        assert_eq!(video_format_from_fourcc(0x3259_5559), VideoFormat::Yuy2); // YUY2
        assert_eq!(video_format_from_fourcc(0x5559_5659), VideoFormat::Yvyu); // YVYU

        // make_fourcc packing: first char = lowest byte.
        assert_eq!(make_fourcc(b'U', b'Y', b'V', b'Y'), 0x5956_5955);
    }
}
