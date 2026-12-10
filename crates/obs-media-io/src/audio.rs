//! Audio helper functions (P2-01.2).
//!
//! Ported verbatim from the pinned OBS 33.0.1 checkout:
//! `libobs/media-io/audio-io.h` (the static-inline helpers) and the
//! `util_mul_div64` formula of `libobs/util/util_uint64.h` as specified by
//! S-013 R09.
//!
//! Arithmetic note (S-013 R09): the size helpers compute in `size_t` (LP64:
//! `usize`), the time helpers in **wrapping** `u64` — the C formula, not the
//! exact 128-bit value (`obs-util-small::util_mul_div64` saturates instead
//! and does NOT match conformance vector `mediaconv/41-audio-time`, e.g.
//! `frames_to_ns rate=1 frames=u64::MAX` wraps to `18446744072709551616`
//! there, not `u64::MAX`).
//!
//! Pitfall D-3: C `audio_frames_to_ns(0, n)` divides by zero (SIGFPE); the
//! conformance vector records `result crash` for it. The Rust port returns
//! [`ZeroSampleRate`] instead of panicking (typed deviation, documented).

use crate::enums::{AudioFormat, SpeakerLayout};

/// C `get_audio_channels` (audio-io.h). `UNKNOWN` and every value that is
/// not a defined layout (7, 9, 99, …) yield 0.
#[must_use]
pub fn get_audio_channels(speakers: SpeakerLayout) -> u32 {
    match speakers {
        SpeakerLayout::Mono => 1,
        SpeakerLayout::Stereo => 2,
        SpeakerLayout::Point21 => 3,
        SpeakerLayout::Point40 => 4,
        SpeakerLayout::Point41 => 5,
        SpeakerLayout::Point51 => 6,
        SpeakerLayout::Point71 => 8,
        SpeakerLayout::Unknown => 0,
        // The C switch has no default: an out-of-range integer falls through
        // to the trailing `return 0`. Such values cannot be represented in
        // the Rust enum (TryFrom rejects them), so there is no extra arm.
    }
}

/// C `get_audio_bytes_per_channel` (audio-io.h). `UNKNOWN` and undefined
/// values yield 0.
#[must_use]
pub fn get_audio_bytes_per_channel(format: AudioFormat) -> usize {
    match format {
        AudioFormat::U8Bit | AudioFormat::U8BitPlanar => 1,
        AudioFormat::Bit16 | AudioFormat::Bit16Planar => 2,
        AudioFormat::Float
        | AudioFormat::FloatPlanar
        | AudioFormat::Bit32
        | AudioFormat::Bit32Planar => 4,
        AudioFormat::Unknown => 0,
        // As above: out-of-range integers are rejected by TryFrom.
    }
}

/// C `is_audio_planar` (audio-io.h): true exactly for the four `_PLANAR`
/// formats; `UNKNOWN` and undefined values are interleaved (false).
#[must_use]
pub fn is_audio_planar(format: AudioFormat) -> bool {
    matches!(
        format,
        AudioFormat::U8BitPlanar
            | AudioFormat::Bit16Planar
            | AudioFormat::Bit32Planar
            | AudioFormat::FloatPlanar
    )
}

/// C `get_audio_planes` (audio-io.h): the channel count for planar formats,
/// 1 otherwise (even for `UNKNOWN` / zero-channel layouts).
#[must_use]
pub fn get_audio_planes(format: AudioFormat, speakers: SpeakerLayout) -> usize {
    if is_audio_planar(format) {
        get_audio_channels(speakers) as usize
    } else {
        1
    }
}

/// C `get_audio_size` (audio-io.h): bytes of ONE plane — a planar layout
/// counts 1 channel, an interleaved one the full channel count.
#[must_use]
pub fn get_audio_size(format: AudioFormat, speakers: SpeakerLayout, frames: u32) -> usize {
    let channels = if is_audio_planar(format) {
        1
    } else {
        get_audio_channels(speakers)
    };
    channels as usize * get_audio_bytes_per_channel(format) * frames as usize
}

/// C `get_total_audio_size` (audio-io.h): bytes of ALL channels.
#[must_use]
pub fn get_total_audio_size(format: AudioFormat, speakers: SpeakerLayout, frames: u32) -> usize {
    get_audio_channels(speakers) as usize * get_audio_bytes_per_channel(format) * frames as usize
}

/// C `util_mul_div64(num, mul, div)` = `(num / div) * mul + ((num % div) *
/// mul) / div` in wrapping `u64` arithmetic (S-013 R09; the C formula of
/// `util/util_uint64.h`, reproduced operation for operation).
///
/// `div == 0` violates the precondition (D-1): the reference raises SIGFPE;
/// this port panics (the `%`/`/` below). [`audio_frames_to_ns`] guards its
/// zero-rate case before calling (D-3).
#[must_use]
pub fn util_mul_div64(num: u64, mul: u64, div: u64) -> u64 {
    let rem = num % div; // panics on div == 0 (D-1, as C's SIGFPE)
    (num / div)
        .wrapping_mul(mul)
        .wrapping_add(rem.wrapping_mul(mul) / div)
}

/// Error of [`audio_frames_to_ns`]: the sample rate is zero.
///
/// The C reference divides by zero here (SIGFPE; conformance vector
/// `mediaconv/41-audio-time` records `result crash`). The port returns this
/// error instead of panicking — deviation D-3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZeroSampleRate;

impl std::fmt::Display for ZeroSampleRate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "audio sample rate is zero (C reference: SIGFPE, D-3)")
    }
}

impl std::error::Error for ZeroSampleRate {}

/// C `audio_frames_to_ns(sample_rate, frames)` (audio-io.h):
/// `util_mul_div64(frames, 1_000_000_000, sample_rate)`.
///
/// D-3 deviation: `sample_rate == 0` returns [`ZeroSampleRate`] (the C
/// reference divides by zero / SIGFPE; vector `41` records `result crash`).
pub fn audio_frames_to_ns(sample_rate: usize, frames: u64) -> Result<u64, ZeroSampleRate> {
    if sample_rate == 0 {
        return Err(ZeroSampleRate);
    }
    Ok(util_mul_div64(frames, 1_000_000_000, sample_rate as u64))
}

/// C `ns_to_audio_frames(sample_rate, ns)` (audio-io.h):
/// `util_mul_div64(ns, sample_rate, 1_000_000_000)`.
///
/// A zero sample rate is NOT an error here: the C formula yields 0 (vector
/// `41`: `ns_to_frames rate=0 ns=5: 0`).
#[must_use]
pub fn ns_to_audio_frames(sample_rate: usize, ns: u64) -> u64 {
    util_mul_div64(ns, sample_rate as u64, 1_000_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Vectors copied from test/conformance/vectors/mediaconv/40-audio-enums.expected
    // (C reference output, golden — not regenerated here).
    // (fmt, spk, frames) -> (channels, bytes_per_channel, planar, planes, size, total)
    type AinfoCase = (i32, i32, u32, (u32, usize, bool, usize, usize, usize));

    #[test]
    fn ainfo_vector_40() {
        let cases: &[AinfoCase] = &[
            (0, 2, 480, (2, 0, false, 1, 0, 0)),
            (1, 2, 480, (2, 1, false, 1, 960, 960)),
            (2, 2, 480, (2, 2, false, 1, 1920, 1920)),
            (3, 2, 480, (2, 4, false, 1, 3840, 3840)),
            (4, 2, 480, (2, 4, false, 1, 3840, 3840)),
            (5, 2, 480, (2, 1, true, 2, 480, 960)),
            (6, 2, 480, (2, 2, true, 2, 960, 1920)),
            (7, 2, 480, (2, 4, true, 2, 1920, 3840)),
            (8, 2, 480, (2, 4, true, 2, 1920, 3840)),
            (4, 0, 1024, (0, 4, false, 1, 0, 0)),
            (8, 0, 1024, (0, 4, true, 0, 4096, 0)),
            (4, 1, 1024, (1, 4, false, 1, 4096, 4096)),
            (8, 1, 1024, (1, 4, true, 1, 4096, 4096)),
            (4, 2, 1024, (2, 4, false, 1, 8192, 8192)),
            (8, 2, 1024, (2, 4, true, 2, 4096, 8192)),
            (4, 3, 1024, (3, 4, false, 1, 12288, 12288)),
            (8, 3, 1024, (3, 4, true, 3, 4096, 12288)),
            (4, 4, 1024, (4, 4, false, 1, 16384, 16384)),
            (8, 4, 1024, (4, 4, true, 4, 4096, 16384)),
            (4, 5, 1024, (5, 4, false, 1, 20480, 20480)),
            (8, 5, 1024, (5, 4, true, 5, 4096, 20480)),
            (4, 6, 1024, (6, 4, false, 1, 24576, 24576)),
            (8, 6, 1024, (6, 4, true, 6, 4096, 24576)),
            (4, 7, 1024, (0, 4, false, 1, 0, 0)),
            (8, 7, 1024, (0, 4, true, 0, 4096, 0)),
            (4, 8, 1024, (8, 4, false, 1, 32768, 32768)),
            (8, 8, 1024, (8, 4, true, 8, 4096, 32768)),
            (4, 9, 1024, (0, 4, false, 1, 0, 0)),
            (8, 9, 1024, (0, 4, true, 0, 4096, 0)),
            (4, 99, 1024, (0, 4, false, 1, 0, 0)),
            (8, 99, 1024, (0, 4, true, 0, 4096, 0)),
            (9, 2, 100, (2, 0, false, 1, 0, 0)),
            (99, 2, 100, (2, 0, false, 1, 0, 0)),
            (4, 2, 0, (2, 4, false, 1, 0, 0)),
            (2, 8, 1, (8, 2, false, 1, 16, 16)),
            (
                4,
                8,
                0xffffffff,
                (8, 4, false, 1, 137_438_953_440, 137_438_953_440),
            ),
            (
                8,
                8,
                0xffffffff,
                (8, 4, true, 8, 17_179_869_180, 137_438_953_440),
            ),
        ];
        for &(fmt, spk, frames, want) in cases {
            let fmt = AudioFormat::try_from(fmt).unwrap_or(AudioFormat::Unknown);
            let spk = SpeakerLayout::try_from(spk).unwrap_or(SpeakerLayout::Unknown);
            // Out-of-range speaker/format values (7, 9, 99) behave like the
            // C switch fall-through: they only affect the helpers that switch
            // on the value; channels/bytes/planar below use the raw integers.
            let channels = match spk {
                SpeakerLayout::Unknown => 0,
                _ => get_audio_channels(spk),
            };
            let bytes = get_audio_bytes_per_channel(fmt);
            let planar = is_audio_planar(fmt);
            let planes = get_audio_planes(fmt, spk);
            let size = get_audio_size(fmt, spk, frames);
            let total = get_total_audio_size(fmt, spk, frames);
            assert_eq!(
                (channels, bytes, planar, planes, size, total),
                want,
                "fmt={fmt:?} spk={spk:?} frames={frames}"
            );
        }
    }

    /// Every defined speaker layout × every defined audio format: the helper
    /// results must equal the closed-form C semantics (channels map, bytes
    /// map, planar set), for zero and non-zero frames.
    #[test]
    fn all_layouts_x_formats() {
        let layouts = [
            SpeakerLayout::Unknown,
            SpeakerLayout::Mono,
            SpeakerLayout::Stereo,
            SpeakerLayout::Point21,
            SpeakerLayout::Point40,
            SpeakerLayout::Point41,
            SpeakerLayout::Point51,
            SpeakerLayout::Point71,
        ];
        let formats = [
            AudioFormat::Unknown,
            AudioFormat::U8Bit,
            AudioFormat::Bit16,
            AudioFormat::Bit32,
            AudioFormat::Float,
            AudioFormat::U8BitPlanar,
            AudioFormat::Bit16Planar,
            AudioFormat::Bit32Planar,
            AudioFormat::FloatPlanar,
        ];
        let want_channels = |s: SpeakerLayout| match s {
            SpeakerLayout::Unknown => 0,
            SpeakerLayout::Mono => 1,
            SpeakerLayout::Stereo => 2,
            SpeakerLayout::Point21 => 3,
            SpeakerLayout::Point40 => 4,
            SpeakerLayout::Point41 => 5,
            SpeakerLayout::Point51 => 6,
            SpeakerLayout::Point71 => 8,
        };
        for &spk in &layouts {
            for &fmt in &formats {
                for frames in [0u32, 1, 1024] {
                    let ch = get_audio_channels(spk);
                    assert_eq!(ch, want_channels(spk), "{spk:?}");
                    let bpc = get_audio_bytes_per_channel(fmt);
                    let planar = is_audio_planar(fmt);
                    assert_eq!(
                        get_audio_planes(fmt, spk),
                        if planar { ch as usize } else { 1 }
                    );
                    assert_eq!(
                        get_audio_size(fmt, spk, frames),
                        (if planar { 1 } else { ch as usize }) * bpc * frames as usize
                    );
                    assert_eq!(
                        get_total_audio_size(fmt, spk, frames),
                        ch as usize * bpc * frames as usize
                    );
                }
            }
        }
    }

    // Vectors copied from test/conformance/vectors/mediaconv/41-audio-time.expected
    // (C reference output, golden). The `rate=0 frames` line is the D-3
    // crash case: C records `result crash`, the port returns an error.
    #[test]
    fn audio_time_vector_41() {
        let cases: &[(bool, u64, u64, u64)] = &[
            // (frames_to_ns?, rate, input, output)
            (true, 48000, 0, 0),
            (true, 48000, 1, 20_833),
            (true, 48000, 48000, 1_000_000_000),
            (true, 48000, 1024, 21_333_333),
            (true, 44100, 1, 22_675),
            (true, 44100, 44100, 1_000_000_000),
            (true, 44100, 1000, 22_675_736),
            (true, 1_000_000_000, 7, 7),
            (true, 3, 1, 333_333_333),
            (true, 3, 2, 666_666_666),
            (true, 96000, 123_456_789, 1_286_008_218_750),
            (false, 48000, 0, 0),
            (false, 48000, 1_000_000_000, 48000),
            (false, 48000, 20_833, 0),
            (false, 48000, 20_834, 1),
            (false, 48000, 999_999_999, 47999),
            (false, 44100, 1_000_000_000, 44100),
            (false, 44100, 22_675, 0),
            (false, 44100, 22_676, 1),
            (false, 1_000_000_000, 5, 5),
            (false, 3, 999_999_999, 2),
            (
                true,
                48000,
                0x0000_ffff_ffff_ffff,
                5_864_062_014_805_312_500,
            ),
            (false, 48000, 0x0000_ffff_ffff_ffff, 13_510_798_882),
            (true, 48000, u64::MAX, 6_148_914_691_236_496_372),
            (false, 48000, u64::MAX, 885_443_715_538_058),
            (true, 1, u64::MAX, 18_446_744_072_709_551_616), // wrapping, not u64::MAX
            (true, 1, 100_000_000_000, 7_766_279_631_452_241_920),
            (false, 0, 5, 0), // rate 0: C yields 0, no crash
            (false, 48000, 0x7fff_ffff_ffff_ffff, 442_721_857_769_029),
        ];
        for &(to_ns, rate, input, want) in cases {
            if to_ns {
                assert_eq!(
                    audio_frames_to_ns(rate as usize, input),
                    Ok(want),
                    "rate={rate} in={input}"
                );
            } else {
                assert_eq!(
                    ns_to_audio_frames(rate as usize, input),
                    want,
                    "rate={rate} in={input}"
                );
            }
        }
    }

    /// D-3: zero sample rate returns the error instead of the C SIGFPE.
    #[test]
    fn zero_sample_rate_errors() {
        assert_eq!(audio_frames_to_ns(0, 0), Err(ZeroSampleRate));
        assert_eq!(audio_frames_to_ns(0, 48000), Err(ZeroSampleRate));
        // ns_to_audio_frames with rate 0 is fine (vector 41: 0).
        assert_eq!(ns_to_audio_frames(0, 5), 0);
    }

    /// `util_mul_div64` wrapping semantics (R09): the C formula operation
    /// for operation, including the overflow cases the exact 128-bit value
    /// would answer differently (documented deviation from the exact value,
    /// matching the C reference and vector 41).
    #[test]
    fn mul_div64_wrapping() {
        assert_eq!(util_mul_div64(0, 5, 3), 0);
        assert_eq!(util_mul_div64(10, 3, 4), 7); // (10/4)*3 + (2*3)/4
        assert_eq!(
            util_mul_div64(u64::MAX, 1_000_000_000, 1),
            18_446_744_072_709_551_616
        );
        assert_eq!(
            util_mul_div64(1_000_000_000_000_000, 1_000_000_000_000_000, 1_000_000_000),
            3_875_820_019_684_212_736
        ); // 10^21 mod 2^64 — wrapping, the exact value does not fit
    }

    /// div == 0 panics like C's SIGFPE (D-1).
    #[test]
    #[should_panic]
    fn mul_div64_div0_panics() {
        let _ = util_mul_div64(1, 2, 0);
    }
}
