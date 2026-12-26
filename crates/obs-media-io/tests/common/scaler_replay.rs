//! The shared scaler-golden replay (P2-03.4) — the exact buffer layout,
//! LCG fill, wrapper invocation and FNV-1a-64 hashing of the 8 C reference
//! conversions of `test/scaler-ref/conversions.golden`, shared by **both**
//! Rust consumers so the two replays cannot diverge:
//!
//! - `crates/obs-media-io/tests/scaler_golden.rs` — the gated `#[test]`
//!   (exact FFmpeg-version match against the golden's provenance header,
//!   loud skip otherwise);
//! - `crates/obs-media-io/examples/scaler_ref_compare.rs` — the manual
//!   line-stream diff workflow (the golden-regen check).
//!
//! The C side is `test/scaler-ref/scaler_ref.c` (the pinned OBS C scaler
//! against the host FFmpeg); the buffer conventions are pinned in both
//! harness headers and the golden's provenance header:
//!
//! - planes are allocated with the format's NATURAL stride (bytes-per-sample
//!   times the chroma-aware width, no 32-alignment padding) and natural
//!   plane heights (h >> 1 for 4:2:0/4:2:2 chroma), so every output byte
//!   the scaler is supposed to write is written; the output blocks are
//!   zero-filled (libswscale 7.1.5 leaves a few scattered bytes per row
//!   unwritten in some output formats — the zero-fill makes those gap
//!   bytes deterministic (0) on both sides);
//! - the INPUT planes live in ONE contiguous block at the video_frame_init
//!   (R23) plane offsets — 32-aligned plane sizes, back to back — plus 64
//!   bytes of trailing slack, all LCG-filled with one continuous stream
//!   (the slack absorbs libswscale 7.1.5's one-byte-past-the-last-row read
//!   on the colourspace path, deterministically);
//! - the hash is FNV-1a 64 over the output plane bytes in plane order
//!   (linesize times plane_height each).
//!
//! Included via `#[path]` by the two consumers above (the `tests/common/`
//! helper-dir pattern — no test target of its own; the matrix checker
//! skips it). The whole module is feature-gated at the declaration site
//! (`#[cfg(feature = "swscale")]`) in both includers.

use obs_media_io::enums::{
    VideoColorspace, VideoFormat, VideoRangeType, VideoScaleInfo, VideoScaleType,
};
use obs_media_io::frame::VideoFrame;
use obs_media_io::scaler::Scaler;
use obs_media_io::scaler_ffmpeg::video_scaler_create;

/// One golden `case` line — `case <n> <name> src=<fmt>:<w>x<h>:<range>:<cs>
/// dst=… type=<t> fnv=<hex>` minus the `case ` prefix — replayed through
/// the Rust wrapper ([`video_scaler_create`] + [`Scaler::scale`]) with the
/// C harness's exact buffers, and the computed line returned in the
/// harness's format.
///
/// The caller compares the returned line against the golden's own line
/// (`case {rest}`): full-line equality covers the parameter round-trip
/// (format names, geometry, range, colorspace, scale type) **and** the
/// FNV-1a-64 output hash. `Err` is a replay problem (malformed line,
/// creation or scale failure) — never a hash mismatch (that is the
/// caller's comparison).
pub fn replay_case(rest: &str) -> Result<String, String> {
    let mut it = rest.split_whitespace();
    // Every malformed-token path returns `Err` — the documented contract
    // above (no `.expect()`s: a malformed golden line is a replay problem,
    // not a crash). The index is parsed first so the later messages can
    // carry it.
    let index_token = it
        .next()
        .ok_or_else(|| "malformed case line: missing index".to_owned())?;
    let index: usize = index_token
        .parse()
        .map_err(|_| format!("malformed case line: non-numeric index {index_token:?}"))?;
    let name = it
        .next()
        .ok_or_else(|| format!("case {index}: missing name"))?
        .to_owned();
    let src = parse_side(
        it.next()
            .ok_or_else(|| format!("case {index}: missing src token"))?
            .strip_prefix("src=")
            .ok_or_else(|| format!("case {index}: malformed src token"))?,
    )?;
    let dst = parse_side(
        it.next()
            .ok_or_else(|| format!("case {index}: missing dst token"))?
            .strip_prefix("dst=")
            .ok_or_else(|| format!("case {index}: malformed dst token"))?,
    )?;
    let type_name = it
        .next()
        .ok_or_else(|| format!("case {index}: missing type token"))?
        .strip_prefix("type=")
        .ok_or_else(|| format!("case {index}: malformed type token"))?;
    // The trailing `fnv=<hex>` token is the expected value — checked by the
    // caller's full-line comparison (the computed hash round-trips).
    let scale_type = match type_name {
        "default" => VideoScaleType::Default,
        "point" => VideoScaleType::Point,
        "fast_bilinear" => VideoScaleType::FastBilinear,
        "bilinear" => VideoScaleType::Bilinear,
        "bicubic" => VideoScaleType::Bicubic,
        other => return Err(format!("case {index}: unknown type {other:?}")),
    };

    // The natural-stride plane layouts (the C harness's table — the same
    // factors/divisors per format).
    let src_layout = layout(src.format)?;
    let dst_layout = layout(dst.format)?;

    // Buffers (the C harness's layout, bit for bit): the input planes live
    // in ONE contiguous block at the video_frame_init (R23) offsets —
    // 32-aligned plane sizes back to back — plus 64 bytes of trailing
    // slack, the whole block LCG-filled with one continuous stream (the
    // slack absorbs libswscale 7.1.5's one-byte-past-the-last-row read on
    // the colourspace path; see the module docs). Natural strides
    // (linesize = bps * (width >> width_div), plane height = height >>
    // height_div). The output planes are per-plane blocks, zero-filled
    // (the harness's `memset 0`): libswscale 7.1.5 leaves a few scattered
    // bytes per row unwritten in some output formats (verified directly +
    // under valgrind), and the scaler's copy passes them through — the
    // zero-fill makes those gap bytes deterministic (0) on both sides, and
    // matches the harness's zero-filled malloc blocks observationally for
    // every byte the scaler writes (natural stride <= internal stride).
    const SLACK: usize = 64;
    let mut in_offsets = [0usize; 4];
    let mut in_linesizes = [0u32; 4];
    let mut in_total = 0usize;
    for p in 0..src_layout.0 {
        let ls = src_layout.1[p] * (src.w >> src_layout.2[p]);
        let h = src.h >> src_layout.3[p];
        in_linesizes[p] = ls;
        in_offsets[p] = in_total;
        let plane_size = (ls as usize) * (h as usize);
        in_total += (plane_size + 31) & !31usize; /* align32, R23 */
    }
    let mut in_block = vec![0u8; in_total + SLACK];
    fill_lcg(&mut in_block, index);

    let mut dst_planes: Vec<(Vec<u8>, u32)> = Vec::new();
    for p in 0..dst_layout.0 {
        let ls = dst_layout.1[p] * (dst.w >> dst_layout.2[p]);
        let h = dst.h >> dst_layout.3[p];
        dst_planes.push((vec![0u8; (ls as usize) * (h as usize)], ls));
    }

    let src_info = VideoScaleInfo {
        format: src.format,
        width: src.w,
        height: src.h,
        range: src.range,
        colorspace: src.colorspace,
    };
    let dst_info = VideoScaleInfo {
        format: dst.format,
        width: dst.w,
        height: dst.h,
        range: dst.range,
        colorspace: dst.colorspace,
    };

    let mut scaler: Box<dyn Scaler> = video_scaler_create(&dst_info, &src_info, scale_type)
        .map_err(|e| format!("case {index} {name}: video_scaler_create failed: {e:?}"))?;

    // SAFETY: the frame structs point into `in_block`/`dst_planes` above,
    // which outlive the scale call and are not moved/reallocated during
    // it; the plane pointers/linesizes match the layout the C harness used.
    let mut src_frame = VideoFrame::default();
    let mut dst_frame = VideoFrame::default();
    for p in 0..src_layout.0 {
        src_frame.data[p] = in_block[in_offsets[p]..].as_ptr().cast_mut();
        src_frame.linesize[p] = in_linesizes[p];
    }
    for (p, (buf, ls)) in dst_planes.iter_mut().enumerate() {
        dst_frame.data[p] = buf.as_mut_ptr();
        dst_frame.linesize[p] = *ls;
    }

    let status = scaler.scale(&mut dst_frame, &src_frame);
    if status != obs_media_io::scaler::ScalerStatus::Success {
        return Err(format!(
            "case {index} {name}: scaler.scale failed: {status:?}"
        ));
    }

    let mut h: u64 = 0xcbf29ce484222325;
    for (p, (buf, _)) in dst_planes.iter().enumerate() {
        let ls = dst_frame.linesize[p] as usize;
        let ph = dst.h as usize >> dst_layout.3[p];
        for &b in &buf[..ls * ph] {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100000001b3);
        }
    }

    Ok(format!(
        "case {index} {name} src={fmt}:{w}x{h2}:{range}:{cs} dst={dfmt}:{dw}x{dh}:{drange}:{dcs} type={type_name} fnv={h:016x}",
        fmt = format_name(src.format),
        w = src.w,
        h2 = src.h,
        range = range_name(src.range),
        cs = cs_name(src.colorspace),
        dfmt = format_name(dst.format),
        dw = dst.w,
        dh = dst.h,
        drange = range_name(dst.range),
        dcs = cs_name(dst.colorspace),
    ))
}

/// The LCG fill (the C harness's, bit for bit): state = state * Knuth
/// multiplier + increment (mod 2^64), byte = state >> 33; seed = golden
/// ratio constant + the 1-based case number (the C harness: 0-based index
/// + 1 — the same value the golden's `case N` carries).
fn fill_lcg(buf: &mut [u8], index: usize) {
    let mut state: u64 = 0x2545F4914F6CDD1D + index as u64;
    for b in buf {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *b = (state >> 33) as u8;
    }
}

/// One golden line's src/dst side (parsed from the golden's name vocabulary).
struct Side {
    format: VideoFormat,
    w: u32,
    h: u32,
    range: VideoRangeType,
    colorspace: VideoColorspace,
}

fn parse_side(token: &str) -> Result<Side, String> {
    let mut parts = token.split(':');
    let format = match parts.next() {
        Some("i420") => VideoFormat::I420,
        Some("nv12") => VideoFormat::Nv12,
        Some("yuy2") => VideoFormat::Yuy2,
        Some("uyvy") => VideoFormat::Uyvy,
        Some("rgba") => VideoFormat::Rgba,
        Some("i444") => VideoFormat::I444,
        Some("i010") => VideoFormat::I010,
        Some("p010") => VideoFormat::P010,
        other => return Err(format!("unknown format {other:?}")),
    };
    let geom = parts.next().ok_or("missing geometry")?;
    let (w, h) = geom.split_once('x').ok_or("bad geometry")?;
    let range = match parts.next() {
        Some("default") => VideoRangeType::Default,
        Some("partial") => VideoRangeType::Partial,
        Some("full") => VideoRangeType::Full,
        other => return Err(format!("unknown range {other:?}")),
    };
    let colorspace = match parts.next() {
        Some("default") => VideoColorspace::Default,
        Some("601") => VideoColorspace::Cs601,
        Some("709") => VideoColorspace::Cs709,
        other => return Err(format!("unknown colorspace {other:?}")),
    };
    Ok(Side {
        format,
        w: w.parse().map_err(|_| "bad width".to_owned())?,
        h: h.parse().map_err(|_| "bad height".to_owned())?,
        range,
        colorspace,
    })
}

/// (plane count, per-plane bytes-per-sample, per-plane chroma width divisor,
/// per-plane height divisor) — the C harness's natural-stride table
/// (stride = bps * (w >> width_div), height = h >> height_div).
type Layout = (usize, [u32; 4], [u32; 4], [u32; 4]);

/// The natural-stride plane layout of `format` (the C harness's table).
fn layout(format: VideoFormat) -> Result<Layout, String> {
    Ok(match format {
        VideoFormat::I420 => (3, [1, 1, 1, 0], [0, 1, 1, 0], [0, 1, 1, 0]),
        VideoFormat::Nv12 => (2, [1, 2, 0, 0], [0, 1, 0, 0], [0, 1, 0, 0]),
        VideoFormat::Yuy2 | VideoFormat::Uyvy => (1, [2, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]),
        VideoFormat::Rgba => (1, [4, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]),
        VideoFormat::I444 => (3, [1, 1, 1, 0], [0, 0, 0, 0], [0, 0, 0, 0]),
        VideoFormat::I010 => (3, [2, 2, 2, 0], [0, 1, 1, 0], [0, 1, 1, 0]),
        VideoFormat::P010 => (2, [2, 2, 0, 0], [0, 0, 0, 0], [0, 1, 0, 0]),
        _ => return Err(format!("no layout for {format:?}")),
    })
}

fn format_name(format: VideoFormat) -> &'static str {
    match format {
        VideoFormat::I420 => "i420",
        VideoFormat::Nv12 => "nv12",
        VideoFormat::Yuy2 => "yuy2",
        VideoFormat::Uyvy => "uyvy",
        VideoFormat::Rgba => "rgba",
        VideoFormat::I444 => "i444",
        VideoFormat::I010 => "i010",
        VideoFormat::P010 => "p010",
        _ => "?",
    }
}

fn range_name(range: VideoRangeType) -> &'static str {
    match range {
        VideoRangeType::Default => "default",
        VideoRangeType::Partial => "partial",
        VideoRangeType::Full => "full",
    }
}

fn cs_name(cs: VideoColorspace) -> &'static str {
    match cs {
        VideoColorspace::Default => "default",
        VideoColorspace::Cs601 => "601",
        VideoColorspace::Cs709 => "709",
        _ => "?",
    }
}

/// Bug-review regression (P2-03.4 bug review, rounds 1–2): the documented
/// contract of [`replay_case`] — "`Err` is a replay problem (malformed
/// line, …)" — must hold for **every** malformed-token path. The first
/// six lines each reach one of the six positions that were `.expect()`
/// panics before the round-1 fix — one line per position: missing index,
/// non-numeric index, missing name, missing src token, missing dst token,
/// missing type token. The remaining lines reach the `strip_prefix`
/// positions that already returned `Err` before the fix (wrong or absent
/// token prefixes). Every line must return `Err` (a panic fails this
/// test). The lines fail at parse time, before any scaler is created, so
/// this needs no FFmpeg at runtime — the module's feature gate (at both
/// `#[path]` declaration sites) is the only gate.
///
/// Placement: inside the shared module (not `tests/scaler_golden.rs`) so
/// the contract is pinned next to the function it documents; `cfg(test)`
/// is false in the example build, so the test runs exactly once — in the
/// test binary that includes this module.
#[cfg(test)]
mod tests {
    use super::replay_case;

    #[test]
    fn malformed_case_lines_return_err_never_panic() {
        let malformed = [
            // --- the six positions that were `.expect()` panics before the
            // --- round-1 fix — one line per position:
            // missing index (empty line)
            "",
            // non-numeric index
            "x name src=i420:8x8:default:default dst=i420:8x8:default:default type=default fnv=0",
            // missing name (the line ends after the index)
            "1",
            // missing src token (the line ends after the name)
            "1 name",
            // missing dst token (the line ends after src — the src value
            // parses, so the dst lookup is reached and finds no token)
            "1 name src=i420:8x8:default:default",
            // missing type token (the line ends after dst)
            "1 name src=i420:8x8:default:default dst=i420:8x8:default:default",
            // --- the `strip_prefix` positions, which already returned Err
            // --- before the round-1 fix — pinned together:
            // no src token in the line — the dst token is swallowed as the
            // name, so the src lookup fails on the type token (malformed
            // src token)
            "1 dst=i420:8x8:default:default type=default fnv=0",
            // wrong prefix — the dst token lands in the src slot (malformed
            // src token)
            "1 name dst=i420:8x8:default:default type=default fnv=0",
            // wrong prefix — the type token lands in the dst slot (malformed
            // dst token)
            "1 name src=i420:8x8:default:default type=default fnv=0",
            // wrong prefixes — srcX/dstY/typeZ (malformed src token)
            "1 name srcX=i420:8x8:default:default dstY=i420:8x8:default:default typeZ=default",
            // wrong prefix — typeZ after valid src/dst (malformed type token)
            "1 name src=i420:8x8:default:default dst=i420:8x8:default:default typeZ=default",
        ];
        for line in malformed {
            assert!(
                replay_case(line).is_err(),
                "a malformed line must return Err, not panic or succeed: {line:?}"
            );
        }
    }
}
