//! P2-03.2: the swscale-backed scaler — integration tests (feature-gated:
//! the whole file needs the `swscale` feature + the system libswscale/
//! libavutil; the default build skips it — see `src/scaler_ffmpeg.rs`).
//!
//! The version-independent surface: creation through the public API
//! ([`video_scaler_create`]), the [`Scaler`] trait integration (trait
//! object + the factory's `Arc<Mutex<…>>` sharing), the R35/Q-10 error
//! paths **through the real scaler inside `video_output`** (the
//! `video_input_init: …` log lines the video-output seam emits), and the
//! scaler's own `blog` lines through the injected [`LogSink`].
//!
//! The exact output bytes vs the pinned C are the golden comparison —
//! automated in `scaler_golden.rs` (P2-03.4: an exact FFmpeg-version-match
//! gate against the golden's provenance header, loud skip on a mismatch;
//! the hashes are FFmpeg-version-specific, hence the gate) and shared with
//! the `examples/scaler_ref_compare.rs` manual line-diff workflow (the
//! `test/scaler-ref/` goldens). The mapping tables themselves are
//! pinned by the inline unit tests in `src/scaler_ffmpeg.rs`.
//!
//! Note: `VIDEO_SCALE_BILINEAR` (the C's `SWS_BILINEAR | SWS_AREA`) is
//! rejected by FFmpeg 7.1.5's `sws_init_context` ("Exactly one scaler
//! algorithm must be chosen") — the C reference fails identically on this
//! host; the failure is FFmpeg-version-dependent, so no committed test
//! pins it (upstream OBS never passes BILINEAR — video-io passes
//! FAST_BILINEAR, S-044 R35).

#![cfg(feature = "swscale")]

use std::sync::{Arc, Mutex};

use obs_media_io::enums::{
    VideoColorspace, VideoFormat, VideoRangeType, VideoScaleInfo, VideoScaleType,
};
use obs_media_io::frame::{VideoFrame, video_frame_free, video_frame_init};
use obs_media_io::scaler::{Scaler, ScalerStatus};
use obs_media_io::scaler_ffmpeg::{factory, video_scaler_create};
use obs_media_io::video_output::{
    LogLevel, VideoOutput, VideoOutputInfo, VideoOutputOptions, open,
};

fn info(format: VideoFormat, w: u32, h: u32) -> VideoScaleInfo {
    VideoScaleInfo {
        format,
        width: w,
        height: h,
        range: VideoRangeType::Partial,
        colorspace: VideoColorspace::Cs709,
    }
}

/// The recorded `(level, message)` pairs, shared with the sink.
type Lines = Arc<Mutex<Vec<(LogLevel, String)>>>;

/// A recording [`LogSink`](obs_media_io::video_output::LogSink): the
/// `(level, message)` pairs in order.
fn recording_sink() -> (obs_media_io::video_output::LogSink, Lines) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink_lines = Arc::clone(&lines);
    let sink: obs_media_io::video_output::LogSink = Arc::new(move |level, msg| {
        sink_lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((level, msg.to_owned()));
    });
    (sink, lines)
}

/// The base video-output info (I420 30/1 16x8 — the video_output test
/// convention).
fn output_info() -> VideoOutputInfo {
    VideoOutputInfo {
        name: Some("t".to_owned()),
        format: VideoFormat::I420,
        fps_num: 30,
        fps_den: 1,
        width: 16,
        height: 8,
        cache_size: 4,
        colorspace: VideoColorspace::Cs709,
        range: VideoRangeType::Partial,
    }
}

extern "C" fn noop_cb(_param: usize, _data: &mut obs_media_io::enums::VideoData) {}

/// The public creation returns a usable `Box<dyn Scaler>` for the four
/// scale types FFmpeg accepts end-to-end (BILINEAR — the C's
/// `SWS_BILINEAR|SWS_AREA` — is FFmpeg-version-dependent, see the file
/// docs) and scales through the trait object.
#[test]
fn create_returns_a_boxed_scaler_and_scales_through_the_trait() {
    let dst = info(VideoFormat::I420, 4, 4);
    let src = info(VideoFormat::I420, 8, 8);
    for flags in [
        VideoScaleType::Default,
        VideoScaleType::Point,
        VideoScaleType::FastBilinear,
        VideoScaleType::Bicubic,
    ] {
        let mut scaler: Box<dyn Scaler> = video_scaler_create(&dst, &src, flags)
            .unwrap_or_else(|e| panic!("I420 8x8→4x4 with {flags:?} must create: {e:?}"));

        let mut src_frame = VideoFrame::default();
        let mut dst_frame = VideoFrame::default();
        video_frame_init(&mut src_frame, VideoFormat::I420 as i32, 8, 8).expect("src");
        video_frame_init(&mut dst_frame, VideoFormat::I420 as i32, 4, 4).expect("dst");
        // A neutral-chroma 0x80 fill: every plane constant, so any filter
        // (bilinear/point/bicubic) maps it to ~0x80 everywhere.
        // SAFETY: plane 0 covers linesize[0]*8 bytes, the chroma planes
        // linesize[i]*4 (video_frame_init, R23; I420 8x8).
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
            ScalerStatus::Success,
            "{flags:?} must scale"
        );
        // All three planes written with ~0x80 (the neutral source).
        // SAFETY: each dst plane covers linesize[i] * plane_height bytes;
        // reading plane 0's first row is in bounds.
        let row = unsafe {
            std::slice::from_raw_parts(dst_frame.data[0], dst_frame.linesize[0] as usize)
        };
        assert!(
            row.iter().all(|&b| (0x70..=0x90).contains(&b)),
            "{flags:?}: plane 0 row must be ~0x80, got {row:?}"
        );

        video_frame_free(&mut src_frame);
        video_frame_free(&mut dst_frame);
    }
}

/// Q-10 / R35 through the public API: every `AV_PIX_FMT_NONE` mapping
/// (NONE/AYUV on either side, plus V210/R10L — the C's `default` arm) is
/// rejected with `BadConversion`.
#[test]
fn none_conversions_are_rejected_bad_conversion() {
    for format in [
        VideoFormat::None,
        VideoFormat::Ayuv,
        VideoFormat::V210,
        VideoFormat::R10l,
    ] {
        let ok = info(VideoFormat::I420, 8, 8);
        let bad = info(format, 8, 8);
        assert_eq!(
            video_scaler_create(&bad, &ok, VideoScaleType::FastBilinear).err(),
            Some(ScalerStatus::BadConversion),
            "dst {format:?}"
        );
        assert_eq!(
            video_scaler_create(&ok, &bad, VideoScaleType::FastBilinear).err(),
            Some(ScalerStatus::BadConversion),
            "src {format:?}"
        );
    }
}

/// The factory wires the scaler into the video-output seam: a `NONE`
/// conversion fails the connect with the R35/Q-10 line, a valid conversion
/// connects, and a geometry the real scaler cannot allocate fails with the
/// generic line — both the scaler's own `blog` WARNING and the
/// `video_input_init: Failed to create scaler` ERROR land in the sink.
#[test]
fn factory_drives_the_video_output_connect_error_paths() {
    // (a) Q-10: the NONE conversion reaches the scaler and is rejected —
    // the connect fails with exactly the R35 line (the scaler itself logs
    // nothing before the format check — verbatim C).
    let (sink, lines) = recording_sink();
    let out: VideoOutput = open(
        &output_info(),
        &VideoOutputOptions {
            scaler_factory: Some(factory(Some(Arc::clone(&sink)))),
            log_sink: Some(sink),
        },
    )
    .expect("valid open");
    let conv_none = info(VideoFormat::None, 16, 8);
    assert!(
        !out.connect(Some(&conv_none), noop_cb, 1),
        "a NONE conversion must fail the connect"
    );
    let lines = lines.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(
        *lines,
        vec![(
            LogLevel::Error,
            "video_input_init: Bad scale conversion type".to_owned()
        )],
        "Q-10/R35: the Bad scale conversion type line, verbatim"
    );
    drop(out);

    // (b) A valid conversion (different format) connects through the real
    // factory — no log lines, the input is active.
    let (sink, lines) = recording_sink();
    let out: VideoOutput = open(
        &output_info(),
        &VideoOutputOptions {
            scaler_factory: Some(factory(Some(Arc::clone(&sink)))),
            log_sink: Some(sink),
        },
    )
    .expect("valid open");
    let conv = info(VideoFormat::Yuy2, 16, 8);
    assert!(
        out.connect(Some(&conv), noop_cb, 2),
        "a YUY2 conv must connect"
    );
    assert!(out.active());
    let lines = lines.lock().unwrap_or_else(|e| e.into_inner());
    assert!(lines.is_empty(), "a successful connect logs nothing");
    drop(out);

    // (c) A geometry the real scaler cannot allocate (width wrapping
    // negative through the u32→i32 conversion, as C's does): the scaler
    // logs its av_image_alloc WARNING, video_output logs the generic R35
    // ERROR, the connect fails.
    let (sink, lines) = recording_sink();
    let out: VideoOutput = open(
        &output_info(),
        &VideoOutputOptions {
            scaler_factory: Some(factory(Some(Arc::clone(&sink)))),
            log_sink: Some(sink),
        },
    )
    .expect("valid open");
    let conv_huge = info(VideoFormat::I420, u32::MAX, 8);
    assert!(
        !out.connect(Some(&conv_huge), noop_cb, 3),
        "an unallocatable conversion must fail the connect"
    );
    let lines = lines.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(
        lines.len(),
        2,
        "the scaler WARNING + the video_output ERROR"
    );
    assert_eq!(lines[0].0, LogLevel::Warning);
    assert!(
        lines[0]
            .1
            .starts_with("video_scaler_create: av_image_alloc failed: "),
        "the scaler's verbatim C line, got {:?}",
        lines[0].1
    );
    assert_eq!(
        lines[1],
        (
            LogLevel::Error,
            "video_input_init: Failed to create scaler".to_owned()
        ),
        "R35: the generic failure line, verbatim"
    );
    drop(out);
}

/// The factory's sharing wrapper: the returned factory produces
/// `Arc<Mutex<dyn Scaler + Send>>` (the `ScalerFactory` type) whose scaler
/// actually scales — the seam video_output injects (S-044 §9).
#[test]
fn factory_produces_the_shared_scaler_and_it_scales() {
    let f = factory(None);
    let dst = info(VideoFormat::I420, 4, 4);
    let src = info(VideoFormat::I420, 8, 8);
    let shared = f(&dst, &src, VideoScaleType::FastBilinear).expect("creates");
    // The Arc<Mutex<…>> type is the factory's own — exercise the lock +
    // the trait call through it.
    let mut scaler = shared.lock().unwrap_or_else(|e| e.into_inner());
    let mut src_frame = VideoFrame::default();
    let mut dst_frame = VideoFrame::default();
    video_frame_init(&mut src_frame, VideoFormat::I420 as i32, 8, 8).expect("src");
    video_frame_init(&mut dst_frame, VideoFormat::I420 as i32, 4, 4).expect("dst");
    // SAFETY: plane 0 covers linesize[0]*8 bytes (video_frame_init, R23).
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
    video_frame_free(&mut src_frame);
    video_frame_free(&mut dst_frame);
}
