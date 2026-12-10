//! Rust-side dump for the local mediaconv cross-check (P2-01, A3).
//!
//! Prints, in the exact line order of the C reference runner
//! (`test/conformance/gen/mediaconv_runner.c`):
//!
//! 1. the `enums` + `layouts` lines of `test/conformance/vectors/mediaconv/
//!    01-enums-layouts.expected`, EXCEPT the `video_frame` and
//!    `media_frames_per_second` lines (those structs are ported by later
//!    subtasks — P2-03 / the frame-rate port), and
//! 2. the `fourcc` lines of `03-fourcc.expected`, numeric only — the vector's
//!    ` (Name)` suffix comes from `get_video_format_name`, which is out of
//!    P2-01 scope.
//!
//! Diff recipe (from the repository root):
//!
//! ```text
//! cargo run -q -p obs-media-io --example mediaconv_dump > /tmp/p201-dump.txt
//! grep -v -e 'video_frame' -e 'media_frames_per_second' \
//!     test/conformance/vectors/mediaconv/01-enums-layouts.expected > /tmp/p201-01.txt
//! sed -E 's/ \([^)]*\)$//' test/conformance/vectors/mediaconv/03-fourcc.expected > /tmp/p201-03.txt
//! diff /tmp/p201-01.txt /tmp/p201-dump.txt   # enums+layouts section
//! ```
//!
//! The fourcc inputs are read from the committed script
//! `test/conformance/scripts/mediaconv/03-fourcc.script`.

use std::fmt::Write as _;
use std::mem::{offset_of, size_of};
use std::path::Path;

use obs_media_io::enums::*;
use obs_media_io::fourcc::video_format_from_fourcc;

fn main() {
    // --- enums + constants (cmd_enums order) ---
    let mut out = String::new();
    for (name, v) in VIDEO_FORMAT_ENUMS {
        let _ = writeln!(out, "{name}={}", *v as i32);
    }
    for (name, v) in VIDEO_TRC_ENUMS {
        let _ = writeln!(out, "{name}={}", *v as i32);
    }
    for (name, v) in VIDEO_COLORSPACE_ENUMS {
        let _ = writeln!(out, "{name}={}", *v as i32);
    }
    for (name, v) in VIDEO_RANGE_TYPE_ENUMS {
        let _ = writeln!(out, "{name}={}", *v as i32);
    }
    for (name, v) in VIDEO_SCALE_TYPE_ENUMS {
        let _ = writeln!(out, "{name}={}", *v as i32);
    }
    let _ = writeln!(out, "VIDEO_OUTPUT_SUCCESS={VIDEO_OUTPUT_SUCCESS}");
    let _ = writeln!(out, "VIDEO_OUTPUT_INVALIDPARAM={VIDEO_OUTPUT_INVALIDPARAM}");
    let _ = writeln!(out, "VIDEO_OUTPUT_FAIL={VIDEO_OUTPUT_FAIL}");
    for (name, v) in AUDIO_FORMAT_ENUMS {
        let _ = writeln!(out, "{name}={}", *v as i32);
    }
    for (name, v) in SPEAKER_LAYOUT_ENUMS {
        let _ = writeln!(out, "{name}={}", *v as i32);
    }
    let _ = writeln!(out, "AUDIO_OUTPUT_SUCCESS={AUDIO_OUTPUT_SUCCESS}");
    let _ = writeln!(out, "AUDIO_OUTPUT_INVALIDPARAM={AUDIO_OUTPUT_INVALIDPARAM}");
    let _ = writeln!(out, "AUDIO_OUTPUT_FAIL={AUDIO_OUTPUT_FAIL}");
    let _ = writeln!(out, "MAX_AV_PLANES={MAX_AV_PLANES}");
    let _ = writeln!(out, "MAX_AUDIO_MIXES={MAX_AUDIO_MIXES}");
    let _ = writeln!(out, "MAX_AUDIO_CHANNELS={MAX_AUDIO_CHANNELS}");
    let _ = writeln!(out, "MAX_DEVICE_INPUT_CHANNELS={MAX_DEVICE_INPUT_CHANNELS}");
    let _ = writeln!(out, "AUDIO_OUTPUT_FRAMES={AUDIO_OUTPUT_FRAMES}");
    let _ = writeln!(out, "TOTAL_AUDIO_SIZE={TOTAL_AUDIO_SIZE}");

    // --- layouts (cmd_layouts order, video_frame / media_frames_per_second
    // lines omitted: later subtasks) ---
    let _ = writeln!(
        out,
        "sizeof(enum video_format)={}",
        size_of::<VideoFormat>()
    );
    let _ = writeln!(
        out,
        "sizeof(enum audio_format)={}",
        size_of::<AudioFormat>()
    );
    let _ = writeln!(
        out,
        "sizeof(enum speaker_layout)={}",
        size_of::<SpeakerLayout>()
    );
    let _ = writeln!(out, "sizeof(struct video_data)={}", size_of::<VideoData>());
    let _ = writeln!(
        out,
        "offsetof(struct video_data,data)={}",
        offset_of!(VideoData, data)
    );
    let _ = writeln!(
        out,
        "offsetof(struct video_data,linesize)={}",
        offset_of!(VideoData, linesize)
    );
    let _ = writeln!(
        out,
        "offsetof(struct video_data,timestamp)={}",
        offset_of!(VideoData, timestamp)
    );
    let _ = writeln!(out, "sizeof(struct audio_data)={}", size_of::<AudioData>());
    let _ = writeln!(
        out,
        "offsetof(struct audio_data,data)={}",
        offset_of!(AudioData, data)
    );
    let _ = writeln!(
        out,
        "offsetof(struct audio_data,frames)={}",
        offset_of!(AudioData, frames)
    );
    let _ = writeln!(
        out,
        "offsetof(struct audio_data,timestamp)={}",
        offset_of!(AudioData, timestamp)
    );
    let _ = writeln!(
        out,
        "sizeof(struct audio_output_data)={}",
        size_of::<AudioOutputData>()
    );
    let _ = writeln!(
        out,
        "sizeof(struct video_scale_info)={}",
        size_of::<VideoScaleInfo>()
    );
    let _ = writeln!(
        out,
        "offsetof(struct video_scale_info,format)={}",
        offset_of!(VideoScaleInfo, format)
    );
    let _ = writeln!(
        out,
        "offsetof(struct video_scale_info,width)={}",
        offset_of!(VideoScaleInfo, width)
    );
    let _ = writeln!(
        out,
        "offsetof(struct video_scale_info,height)={}",
        offset_of!(VideoScaleInfo, height)
    );
    let _ = writeln!(
        out,
        "offsetof(struct video_scale_info,range)={}",
        offset_of!(VideoScaleInfo, range)
    );
    let _ = writeln!(
        out,
        "offsetof(struct video_scale_info,colorspace)={}",
        offset_of!(VideoScaleInfo, colorspace)
    );
    let _ = writeln!(
        out,
        "sizeof(struct audio_convert_info)={}",
        size_of::<AudioConvertInfo>()
    );
    let _ = writeln!(
        out,
        "offsetof(struct audio_convert_info,samples_per_sec)={}",
        offset_of!(AudioConvertInfo, samples_per_sec)
    );
    let _ = writeln!(
        out,
        "offsetof(struct audio_convert_info,format)={}",
        offset_of!(AudioConvertInfo, format)
    );
    let _ = writeln!(
        out,
        "offsetof(struct audio_convert_info,speakers)={}",
        offset_of!(AudioConvertInfo, speakers)
    );
    let _ = writeln!(
        out,
        "offsetof(struct audio_convert_info,allow_clipping)={}",
        offset_of!(AudioConvertInfo, allow_clipping)
    );

    // --- fourcc (03-fourcc.script inputs, numeric output) ---
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../test/conformance/scripts/mediaconv/03-fourcc.script");
    let text =
        std::fs::read_to_string(&script).unwrap_or_else(|e| panic!("{}: {e}", script.display()));
    for line in text.lines() {
        let line = line.trim();
        let Some(arg) = line.strip_prefix("fourcc ") else {
            continue; // comments, blanks, other commands
        };
        let arg = arg.trim();
        let v = if let Some(hex) = arg.strip_prefix("0x") {
            u32::from_str_radix(hex, 16).expect("hex fourcc")
        } else {
            let arg = arg.trim_matches('"');
            let b = arg.as_bytes();
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        };
        let _ = writeln!(
            out,
            "fourcc 0x{v:08x} -> {}",
            video_format_from_fourcc(v) as i32
        );
    }

    print!("{out}");
}
