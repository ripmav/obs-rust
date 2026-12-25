//! P2-06.2 — the swresample-backed `Resampler` tests: the trait-seam
//! behaviour (creation shape, `sample_info`, the 4.1 override, the
//! mono-upmix row) **and** the subtask's Done-when — "output within 1
//! LSB of C for 5 conversions" — checked against the pinned C reference
//! itself (`test/swresample-ref/swr_ref.c`, which compiles
//! `audio-resampler-ffmpeg.c` unmodified).
//!
//! ## The 1-LSB definition (applied uniformly)
//!
//! Per-sample max absolute deviation ≤ **1 code of the destination
//! sample format**:
//!
//! - `s16`: |Δ| ≤ 1 (≈ 1/32768 of full scale),
//! - `s32`: |Δ| ≤ 1 (≈ 1/2^31),
//! - `u8`:  |Δ| ≤ 1 code,
//! - `f32`: |Δ| ≤ 2^-23 (≈ 1.19e-7 — 1 ULP at full scale; the conversion
//!   inputs stay in [-1, 1] so this is the tightest meaningful float LSB).
//!
//! `frames` and `ts_offset` must match **exactly** (both are integer
//! arithmetic copied verbatim from the C). The test additionally reports
//! whether the output was in fact byte-identical (both sides run the same
//! libswresample 7.1.5 with identical parameters — the honest expectation;
//! the report states which it actually is).
//!
//! ## The 5 conversions (the Done-when axes)
//!
//! Mirrored bit-for-bit with the dumper's `convs` table (the dumper prints
//! its `spec` line and this test asserts it equals its own table — the two
//! sides cannot drift silently):
//!
//! 1. mono→stereo, S16→S16, 44100→48000 — the speaker-layout → swr channel
//!    mapping + the mono-upmix matrix row 1 + the rate-up path;
//! 2. stereo→5.1, FLT→FLT, 48000→44100 — the default rematrix (stereo
//!    upmix to 5.1) + the rate-down path (filter delay → `ts_offset`);
//! 3. stereo→5.1, S16→S16P, 44100→48000 — the **planar** destination
//!    geometry (6 planes) + the format mapping + rate-up;
//! 4. mono→4.1, S16→S16, 48000→48000 — the `AV_CHANNEL_LAYOUT_4POINT1`
//!    override (the new-API path's quirk) + upmix row 4 (LFE zeroed);
//! 5. stereo→stereo, S32→FLT, 22050→44100, **3 calls** — the rate-up
//!    path + the int→float format conversion + multi-call delay /
//!    `ts_offset` accumulation (the `swr_get_delay` arithmetic across
//!    calls).
//!
//! ## Running
//!
//! The C dumper is located via `SWR_REF_DUMP` (a prebuilt binary), else
//! auto-built with `cc` + `pkg-config` from an OBS checkout found via
//! `SWR_OBS_SOURCE` or the repo-root `libobs` link
//! (`tools/link-obs-source.sh`). If neither resolves, the Done-when test
//! prints a skip notice (the wrapper's other tests still run); on the dev
//! host (FFmpeg 7.1.5 + the pinned checkout) it runs for real — see
//! `test/swresample-ref/run-compare.sh` and the P2-06.2 report.
//!
//! Spec: S-032 R02 (the resampler is a trait) + S-044 R76 (the avio
//! creation site); the trait contract itself is pinned by P2-06.1
//! (`src/resampler.rs`).

#![cfg(feature = "swresample")]

use std::env;
use std::path::PathBuf;
use std::process::Command;

use obs_media_io::audio::{
    get_audio_bytes_per_channel, get_audio_channels, get_audio_planes, is_audio_planar,
};
use obs_media_io::enums::{AudioFormat, MAX_AV_PLANES, ResampleInfo, SpeakerLayout};
use obs_media_io::resampler::{Resampler, ResamplerError};
use obs_media_io::resampler_swresample::{audio_resampler_create, ffi};

/// One conversion of the Done-when set (mirrors the dumper's `convs`).
struct Conv {
    id: u32,
    src: ResampleInfo,
    dst: ResampleInfo,
    calls: u32,
    in_frames: u32,
}

const CONVS: &[Conv] = &[
    Conv {
        id: 1,
        src: ResampleInfo {
            samples_per_sec: 44100,
            format: AudioFormat::Bit16,
            speakers: SpeakerLayout::Mono,
        },
        dst: ResampleInfo {
            samples_per_sec: 48000,
            format: AudioFormat::Bit16,
            speakers: SpeakerLayout::Stereo,
        },
        calls: 1,
        in_frames: 1024,
    },
    Conv {
        id: 2,
        src: ResampleInfo {
            samples_per_sec: 48000,
            format: AudioFormat::Float,
            speakers: SpeakerLayout::Stereo,
        },
        dst: ResampleInfo {
            samples_per_sec: 44100,
            format: AudioFormat::Float,
            speakers: SpeakerLayout::Point51,
        },
        calls: 1,
        in_frames: 1024,
    },
    Conv {
        id: 3,
        src: ResampleInfo {
            samples_per_sec: 44100,
            format: AudioFormat::Bit16,
            speakers: SpeakerLayout::Stereo,
        },
        dst: ResampleInfo {
            samples_per_sec: 48000,
            format: AudioFormat::Bit16Planar,
            speakers: SpeakerLayout::Point51,
        },
        calls: 1,
        in_frames: 1024,
    },
    Conv {
        id: 4,
        src: ResampleInfo {
            samples_per_sec: 48000,
            format: AudioFormat::Bit16,
            speakers: SpeakerLayout::Mono,
        },
        dst: ResampleInfo {
            samples_per_sec: 48000,
            format: AudioFormat::Bit16,
            speakers: SpeakerLayout::Point41,
        },
        calls: 1,
        in_frames: 1024,
    },
    Conv {
        id: 5,
        src: ResampleInfo {
            samples_per_sec: 22050,
            format: AudioFormat::Bit32,
            speakers: SpeakerLayout::Stereo,
        },
        dst: ResampleInfo {
            samples_per_sec: 44100,
            format: AudioFormat::Float,
            speakers: SpeakerLayout::Stereo,
        },
        calls: 3,
        in_frames: 512,
    },
];

// ------------------------------------------------------------- input gen

/// The dumper's xorshift64 (seed 0x2545F4914F6CDD1D), one draw per
/// sample — mirrored bit-for-bit.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// One draw → a deterministic f32 in [-1, -0.5] ∪ [0.5, 1] (bit-built,
/// then an exact ×0.5 — no rounding-sensitive arithmetic; the dumper's
/// `rnd_f32` mirrored).
fn rnd_f32(x: u64) -> f32 {
    let mut bits = 0x3F00_0000u32 | ((x >> 32) as u32 & 0x007F_FFFF);
    if (x >> 20) & 1 != 0 {
        bits |= 0x8000_0000;
    }
    f32::from_bits(bits) * 0.5
}

fn push_sample(plane: &mut Vec<u8>, av_fmt: i32, x: u64) {
    let bpc = match av_fmt {
        ffi::AV_SAMPLE_FMT_U8 | ffi::AV_SAMPLE_FMT_U8P => 1,
        ffi::AV_SAMPLE_FMT_S16 | ffi::AV_SAMPLE_FMT_S16P => 2,
        ffi::AV_SAMPLE_FMT_S32 | ffi::AV_SAMPLE_FMT_S32P | ffi::AV_SAMPLE_FMT_FLT => 4,
        ffi::AV_SAMPLE_FMT_FLTP => 4,
        other => panic!("bad av fmt {other}"),
    };
    let start = plane.len();
    plane.resize(start + bpc, 0);
    let bytes = &mut plane[start..];
    match av_fmt {
        ffi::AV_SAMPLE_FMT_U8 | ffi::AV_SAMPLE_FMT_U8P => bytes[0] = x as u8,
        ffi::AV_SAMPLE_FMT_S16 | ffi::AV_SAMPLE_FMT_S16P => {
            bytes.copy_from_slice(&((x as u16) as i16).to_le_bytes());
        }
        ffi::AV_SAMPLE_FMT_S32 | ffi::AV_SAMPLE_FMT_S32P => {
            bytes.copy_from_slice(&((x as u32) as i32).to_le_bytes());
        }
        ffi::AV_SAMPLE_FMT_FLT | ffi::AV_SAMPLE_FMT_FLTP => {
            bytes.copy_from_slice(&rnd_f32(x).to_le_bytes());
        }
        _ => unreachable!(),
    }
}

/// The deterministic input planes for a conversion (the dumper's input
/// generation, mirrored: frame-major, then channel; one draw per sample).
fn gen_input(conv: &Conv) -> Vec<Vec<u8>> {
    let n_planes = get_audio_planes(conv.src.format, conv.src.speakers);
    let n_ch = get_audio_channels(conv.src.speakers) as usize;
    let planar = is_audio_planar(conv.src.format);
    let bpc = get_audio_bytes_per_channel(conv.src.format);
    // The AV sample format the C's convert_audio_format maps to.
    let av_fmt = match conv.src.format {
        AudioFormat::Unknown => ffi::AV_SAMPLE_FMT_S16,
        AudioFormat::U8Bit => ffi::AV_SAMPLE_FMT_U8,
        AudioFormat::Bit16 => ffi::AV_SAMPLE_FMT_S16,
        AudioFormat::Bit32 => ffi::AV_SAMPLE_FMT_S32,
        AudioFormat::Float => ffi::AV_SAMPLE_FMT_FLT,
        AudioFormat::U8BitPlanar => ffi::AV_SAMPLE_FMT_U8P,
        AudioFormat::Bit16Planar => ffi::AV_SAMPLE_FMT_S16P,
        AudioFormat::Bit32Planar => ffi::AV_SAMPLE_FMT_S32P,
        AudioFormat::FloatPlanar => ffi::AV_SAMPLE_FMT_FLTP,
    };
    let stride = if planar { bpc } else { n_ch * bpc };
    let mut planes: Vec<Vec<u8>> = (0..n_planes)
        .map(|_| Vec::with_capacity(conv.in_frames as usize * stride))
        .collect();
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for f in 0..conv.in_frames {
        for ch in 0..n_ch {
            let x = rng.next();
            let plane = &mut planes[if planar { ch } else { 0 }];
            let before = plane.len();
            let off = f as usize * stride + if planar { 0 } else { ch * bpc };
            debug_assert_eq!(before, off, "input fill order drifted");
            push_sample(plane, av_fmt, x);
        }
    }
    planes
}

// ------------------------------------------------------------ ref dumper

/// Locate (or auto-build) the C reference dumper.
fn ref_dump() -> Option<PathBuf> {
    if let Ok(p) = env::var("SWR_REF_DUMP") {
        return Some(PathBuf::from(p));
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo = manifest.parent()?.parent()?;
    let dumper_src = repo.join("test/swresample-ref/swr_ref.c");
    if !dumper_src.exists() {
        return None;
    }
    // The OBS checkout: SWR_OBS_SOURCE, else the repo-root libobs link
    // (tools/link-obs-source.sh; gitignored).
    let media_io = match env::var_os("SWR_OBS_SOURCE") {
        Some(src) => Some(PathBuf::from(src).join("libobs/media-io")),
        None => {
            let via_link = repo.join("libobs/media-io");
            via_link.exists().then_some(via_link)
        }
    }?;
    if !media_io.join("audio-resampler-ffmpeg.c").exists() {
        return None;
    }
    let out = env::temp_dir().join("swr_ref_dump_p2_06_2");
    let pkg = Command::new("pkg-config")
        .args([
            "--cflags",
            "--libs",
            "libswresample",
            "libavutil",
            "libavformat",
        ])
        .output()
        .ok()?;
    if !pkg.status.success() {
        return None;
    }
    let flags: Vec<String> = String::from_utf8(pkg.stdout)
        .ok()?
        .split_whitespace()
        .map(String::from)
        .collect();
    let status = Command::new("cc")
        .arg("-O2")
        .arg("-ffp-contract=off")
        .arg("-o")
        .arg(&out)
        .arg(&dumper_src)
        .arg("-I")
        .arg(&media_io)
        .args(&flags)
        .status()
        .ok()?;
    status.success().then_some(out)
}

/// The dumper's output for one conversion id: the per-call
/// `(frames, ts_offset, output bytes)`.
struct RefRun {
    calls: Vec<(u32, u64, Vec<u8>)>,
}

fn run_ref(dump: &PathBuf, id: u32) -> RefRun {
    let output = Command::new(dump)
        .arg(id.to_string())
        .output()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", dump.display()));
    assert!(output.status.success(), "dumper id {id} failed");
    let text = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();

    // The spec line pins the conversion parameters on both sides.
    let conv = &CONVS[id as usize - 1];
    let spec: Vec<String> = lines[0].split(' ').map(String::from).collect();
    assert_eq!(spec[0], "spec");
    assert_eq!(
        spec[1..],
        vec![
            conv.id.to_string(),
            conv.src.samples_per_sec.to_string(),
            (conv.src.format as i32).to_string(),
            (conv.src.speakers as i32).to_string(),
            conv.dst.samples_per_sec.to_string(),
            (conv.dst.format as i32).to_string(),
            (conv.dst.speakers as i32).to_string(),
            conv.calls.to_string(),
            conv.in_frames.to_string(),
        ],
        "the dumper's conversion table drifted from the Rust one"
    );

    let mut calls: Vec<(u32, u64, Vec<u8>)> = Vec::new();
    let mut i = 1;
    while i < lines.len() {
        let fields: Vec<&str> = lines[i].split(' ').collect();
        assert_eq!(
            fields[0], "call",
            "expected a call line, got {:?}",
            lines[i]
        );
        let frames: u32 = fields[3].parse().unwrap();
        assert_eq!(fields[4], "ts_offset");
        let ts: u64 = fields[5].parse().unwrap();
        i += 1;
        let mut bytes = Vec::new();
        while i < lines.len() && lines[i].starts_with("hex ") {
            let hex = &lines[i][4..];
            assert!(hex.len().is_multiple_of(2));
            for pair in hex.as_bytes().chunks(2) {
                let s = std::str::from_utf8(pair).unwrap();
                bytes.push(u8::from_str_radix(s, 16).unwrap());
            }
            i += 1;
        }
        calls.push((frames, ts, bytes));
    }
    assert_eq!(calls.len(), conv.calls as usize, "call count drifted");
    RefRun { calls }
}

// ------------------------------------------------------------- comparison

/// The 1-LSB tolerance of a destination format (the module docs).
fn tolerance(dst_format: AudioFormat) -> f64 {
    match dst_format {
        AudioFormat::Float | AudioFormat::FloatPlanar => 2f64.powi(-23),
        _ => 1.0,
    }
}

/// The per-sample max absolute deviation of `got` vs `expected` in the
/// destination format's code units (the 1-LSB definition, module docs).
fn max_deviation(expected: &[u8], got: &[u8], dst_format: AudioFormat) -> f64 {
    assert_eq!(expected.len(), got.len(), "output length drifted");
    let (bpc, float) = match dst_format {
        AudioFormat::U8Bit | AudioFormat::U8BitPlanar => (1, false),
        AudioFormat::Bit16 | AudioFormat::Bit16Planar => (2, false),
        AudioFormat::Bit32 | AudioFormat::Bit32Planar => (4, false),
        AudioFormat::Float | AudioFormat::FloatPlanar => (4, true),
        AudioFormat::Unknown => (2, false), // C maps Unknown → S16
    };
    assert!(expected.len().is_multiple_of(bpc));
    let mut max = 0.0f64;
    for (e, g) in expected.chunks(bpc).zip(got.chunks(bpc)) {
        if float {
            let a = f32::from_le_bytes(e.try_into().unwrap());
            let b = f32::from_le_bytes(g.try_into().unwrap());
            max = max.max((a as f64 - b as f64).abs());
        } else if bpc == 1 {
            max = max.max((e[0] as i64 - g[0] as i64).abs() as f64);
        } else if bpc == 2 {
            let a = i16::from_le_bytes(e.try_into().unwrap()) as i64;
            let b = i16::from_le_bytes(g.try_into().unwrap()) as i64;
            max = max.max((a - b).abs() as f64);
        } else {
            let a = i32::from_le_bytes(e.try_into().unwrap()) as i64;
            let b = i32::from_le_bytes(g.try_into().unwrap()) as i64;
            max = max.max((a - b).abs() as f64);
        }
    }
    max
}

// ------------------------------------------------------------------ tests

/// The creation shape is destination-first and `sample_info()` returns
/// the `src` argument (the P2-06.1 contract; S-032 R02 / S-044 R76).
#[test]
fn creation_shape_is_destination_first_and_info_round_trips() {
    let dst = ResampleInfo {
        samples_per_sec: 48000,
        format: AudioFormat::Float,
        speakers: SpeakerLayout::Point51,
    };
    let src = ResampleInfo {
        samples_per_sec: 44100,
        format: AudioFormat::Bit16,
        speakers: SpeakerLayout::Stereo,
    };
    let mut rs: Box<dyn Resampler> = audio_resampler_create(&dst, &src).expect("creates");
    assert_eq!(rs.sample_info().samples_per_sec, src.samples_per_sec);
    assert_eq!(rs.sample_info().format, src.format);
    assert_eq!(rs.sample_info().speakers, src.speakers);
    // The reverse order (src, dst) is a *different* resampler — the
    // destination-first shape is observable: swapping the rate pair flips
    // the conversion direction, so 512 input frames yield different output
    // frame counts on the two.
    let mut swapped = audio_resampler_create(&src, &dst).expect("swapped creates");
    // Each resampler must be fed input matching *its own* src geometry:
    // `rs` takes the pair's src (stereo S16 44100 — 2 ch × 2 B per frame,
    // a deterministic pattern); `swapped` takes the pair's dst (Point51 /
    // Float / 48000 — 6 interleaved channels × 4 B per frame), so it gets
    // its own zero buffer sized to that geometry. (Feeding `swapped` the
    // stereo-S16 buffer would make `swr_convert` read 512×6×4 = 12 288 B
    // from a 2 048 B allocation — out of bounds.)
    let input: Vec<u8> = (0..512u32 * 2 * 2).map(|i| (i * 7 % 251) as u8).collect();
    let input_swapped: Vec<u8> = vec![0u8; 512 * 6 * 4];
    let refs: &[&[u8]] = &[&input];
    let refs_swapped: &[&[u8]] = &[&input_swapped];
    let out = rs.resample(refs, 512).unwrap();
    let out_swapped = swapped.resample(refs_swapped, 512).unwrap();
    assert_ne!(
        out.frames, out_swapped.frames,
        "(dst, src) and (src, dst) must not be the same resampler"
    );
}

/// The trait is usable behind `Box<dyn Resampler>` (S-032 §9) and the
/// planar destination geometry is exact (6 planes for 5.1 S16P; entries
/// beyond the dst plane count are empty — the P2-06.1 contract).
#[test]
fn planar_destination_geometry() {
    let dst = ResampleInfo {
        samples_per_sec: 48000,
        format: AudioFormat::Bit16Planar,
        speakers: SpeakerLayout::Point51,
    };
    let src = CONVS[2].src;
    let mut rs: Box<dyn Resampler> = audio_resampler_create(&dst, &src).expect("creates");
    let input = gen_input(&CONVS[2]);
    let refs: Vec<&[u8]> = input.iter().map(|p| p.as_slice()).collect();
    let out = rs.resample(&refs, CONVS[2].in_frames).unwrap();
    let planes = get_audio_planes(dst.format, dst.speakers);
    assert_eq!(planes, 6);
    for (i, plane) in out.planes.iter().enumerate() {
        if i < planes {
            assert!(!plane.is_empty());
            assert_eq!(plane.len() % 2, 0);
        } else {
            assert!(plane.is_empty(), "plane {i} beyond the dst plane count");
        }
    }
}

/// The mono-upmix matrix row 1 is applied: mono→stereo at the **same**
/// rate with a constant input reproduces it on both channels (the matrix
/// guard `input == mono && output_ch > 1`; the P2-06.3 table).
#[test]
fn mono_upmix_row_one_reproduces_a_constant_input() {
    let dst = ResampleInfo {
        samples_per_sec: 48000,
        format: AudioFormat::Bit16,
        speakers: SpeakerLayout::Stereo,
    };
    let src = ResampleInfo {
        samples_per_sec: 48000,
        format: AudioFormat::Bit16,
        speakers: SpeakerLayout::Mono,
    };
    let mut rs = audio_resampler_create(&dst, &src).expect("creates");
    let constant: i16 = 10_000;
    let input: Vec<u8> = constant.to_le_bytes().repeat(512);
    let out = rs.resample(&[&input], 512).unwrap();
    assert!(out.frames > 0);
    let samples: Vec<i16> = out.planes[0]
        .chunks(2)
        .map(|c| i16::from_le_bytes(c.try_into().unwrap()))
        .collect();
    assert_eq!(samples.len() as u32, out.frames * 2);
    for (i, s) in samples.iter().enumerate() {
        assert!(
            (*s - constant).abs() <= 1,
            "sample {i}: {s} vs constant {constant} (upmix row 1 = {{1, 1}})"
        );
    }
}

/// The `SPEAKERS_4POINT1` → `AV_CHANNEL_LAYOUT_4POINT1` override (the
/// new-API path's quirk) + upmix row 4: the LFE channel (index 3 in the
/// 4.1 native order FL/FR/FC/LFE/BC) is zeroed by the matrix.
#[test]
fn four_point_one_override_zeroes_lfe() {
    let dst = ResampleInfo {
        samples_per_sec: 48000,
        format: AudioFormat::Bit16,
        speakers: SpeakerLayout::Point41,
    };
    let src = ResampleInfo {
        samples_per_sec: 48000,
        format: AudioFormat::Bit16,
        speakers: SpeakerLayout::Mono,
    };
    let mut rs = audio_resampler_create(&dst, &src).expect("creates");
    let input: Vec<u8> = 10_000i16.to_le_bytes().repeat(512);
    let out = rs.resample(&[&input], 512).unwrap();
    assert!(out.frames > 0);
    let samples: Vec<i16> = out.planes[0]
        .chunks(2)
        .map(|c| i16::from_le_bytes(c.try_into().unwrap()))
        .collect();
    for frame in samples.chunks(5) {
        // LFE (index 3) zeroed by MONO_UPMIX_MATRIX row 4 = {1,1,1,0,1}.
        assert_eq!(frame[3], 0, "LFE channel must be zeroed");
        for (ch, s) in frame.iter().enumerate() {
            if ch != 3 {
                assert!((s - 10_000).abs() <= 1, "channel {ch}: {s}");
            }
        }
    }
}

/// A creation the C would fail (NULL → `audio_failed` / `connect` false):
/// `SPEAKERS_UNKNOWN` gives 0 channels — `swr_init` rejects it and the
/// port returns `Err(ResamplerError::Create)` (the typed C `NULL`).
#[test]
fn unknown_speakers_creation_fails_like_c() {
    let dst = ResampleInfo {
        samples_per_sec: 48000,
        format: AudioFormat::Bit16,
        speakers: SpeakerLayout::Unknown,
    };
    let src = ResampleInfo {
        samples_per_sec: 44100,
        format: AudioFormat::Bit16,
        speakers: SpeakerLayout::Stereo,
    };
    let created = audio_resampler_create(&dst, &src);
    assert!(matches!(created, Err(ResamplerError::Create)));
}

/// **The Done-when**: 5 conversions, output within 1 LSB of the pinned C
/// reference (the definition + the axes: the module docs). `frames` and
/// `ts_offset` must match exactly; the test reports whether the output is
/// byte-identical or genuinely ≤ 1 LSB (the truth — no relaxation).
#[test]
fn five_conversions_match_the_c_reference_within_one_lsb() {
    let Some(dump) = ref_dump() else {
        eprintln!(
            "SKIP: the C reference dumper is unavailable (no SWR_REF_DUMP, no OBS \
             checkout via SWR_OBS_SOURCE or the repo-root libobs link). Build it \
             with test/swresample-ref/run-compare.sh (or set SWR_REF_DUMP) to \
             run the 1-LSB Done-when."
        );
        return;
    };

    let mut all_identical = true;
    for conv in CONVS {
        let reference = run_ref(&dump, conv.id);
        let mut rs: Box<dyn Resampler> =
            audio_resampler_create(&conv.dst, &conv.src).expect("creates");
        let input = gen_input(conv);
        let refs: Vec<&[u8]> = input.iter().map(|p| p.as_slice()).collect();

        let planes = get_audio_planes(conv.dst.format, conv.dst.speakers);
        let tol = tolerance(conv.dst.format);
        let mut conv_identical = true;
        for (call, (exp_frames, exp_ts, exp_bytes)) in reference.calls.iter().enumerate() {
            let out = rs.resample(&refs, conv.in_frames).expect("resample ok");
            assert_eq!(
                out.frames, *exp_frames,
                "conv {} call {}: frames {} != C {}",
                conv.id, call, out.frames, exp_frames
            );
            assert_eq!(
                out.ts_offset, *exp_ts,
                "conv {} call {}: ts_offset {} != C {} (the swr_get_delay arithmetic)",
                conv.id, call, out.ts_offset, exp_ts
            );
            let got: Vec<u8> = out
                .planes
                .iter()
                .take(planes)
                .flat_map(|p| p.iter().copied())
                .collect();
            assert_eq!(
                got.len(),
                exp_bytes.len(),
                "conv {} call {}: output byte count drifted",
                conv.id,
                call
            );
            let dev = max_deviation(exp_bytes, &got, conv.dst.format);
            assert!(
                dev <= tol,
                "conv {} call {}: max deviation {dev} exceeds 1 LSB (tol {tol})",
                conv.id,
                call
            );
            if dev != 0.0 {
                conv_identical = false;
            }
            eprintln!(
                "conv {} call {}: frames={exp_frames} ts_offset={exp_ts} \
                 max_deviation={dev} (tolerance {tol})",
                conv.id, call
            );
        }
        if !conv_identical {
            all_identical = false;
        }
    }

    eprintln!(
        "1-LSB Done-when: 5 conversions — output is {}",
        if all_identical {
            "BYTE-IDENTICAL to the C reference (max deviation 0 everywhere)"
        } else {
            "genuinely within 1 LSB (not byte-identical)"
        }
    );
}

/// The MAX_AV_PLANES-boundary contract: the interleaved destination has
/// one plane; every other entry is empty (the P2-06.1 `ResampleOutcome`
/// docs — stronger than the C's NULL tail).
#[test]
fn interleaved_destination_has_one_plane() {
    let dst = ResampleInfo {
        samples_per_sec: 48000,
        format: AudioFormat::Bit16,
        speakers: SpeakerLayout::Stereo,
    };
    let src = CONVS[0].src;
    let mut rs: Box<dyn Resampler> = audio_resampler_create(&dst, &src).expect("creates");
    let input = gen_input(&CONVS[0]);
    let refs: Vec<&[u8]> = input.iter().map(|p| p.as_slice()).collect();
    let out = rs.resample(&refs, 256).unwrap();
    assert!(!out.planes[0].is_empty());
    assert!(out.planes[1..].iter().all(|p| p.is_empty()));
    assert_eq!(out.planes.len(), MAX_AV_PLANES);
}
