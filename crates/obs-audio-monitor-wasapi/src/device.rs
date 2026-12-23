//! The pure device-id + format-negotiation logic of the WASAPI backend
//! (S-065-R05/R06, R09, Q-10) — portable on every platform: the COM side
//! that feeds it (the default-endpoint resolver, the mix format) lives in
//! the `#[cfg(windows)]` modules.
//!
//! - [`devices_match`] — C `devices_match` (S-065-R06): the `"default"`
//!   resolution rules + the direct id comparison (no `.monitor` suffix —
//!   unlike PulseAudio, the WASAPI endpoint is the render endpoint
//!   itself).
//! - [`convert_speaker_layout`] — C `convert_speaker_layout` (S-065-R09):
//!   the KSAUDIO channel-mask → OBS speaker-layout table, with the raw
//!   `(enum speaker_layout)channels` fallback.
//! - [`mix_format_speakers`] — the Q-10-guarded channel-mask read
//!   (S-065 §6): the mask is read only for `WAVE_FORMAT_EXTENSIBLE`
//!   formats (the C's unconditional `WAVEFORMATEXTENSIBLE` cast reads
//!   past a plain `WAVEFORMATEX` allocation).

use obs_media_io::enums::SpeakerLayout;

// ------------------------------------------------- channel-mask constants

/// C `SPEAKER_FRONT_LEFT` (mmreg.h) — the `WAVEFORMATEXTENSIBLE`
/// `dwChannelMask` bits (the KSAUDIO masks are composed of these).
pub const SPEAKER_FRONT_LEFT: u32 = 0x1;
/// C `SPEAKER_FRONT_RIGHT` (mmreg.h).
pub const SPEAKER_FRONT_RIGHT: u32 = 0x2;
/// C `SPEAKER_FRONT_CENTER` (mmreg.h).
pub const SPEAKER_FRONT_CENTER: u32 = 0x4;
/// C `SPEAKER_LOW_FREQUENCY` (mmreg.h).
pub const SPEAKER_LOW_FREQUENCY: u32 = 0x8;
/// C `SPEAKER_BACK_LEFT` (mmreg.h).
pub const SPEAKER_BACK_LEFT: u32 = 0x10;
/// C `SPEAKER_BACK_RIGHT` (mmreg.h).
pub const SPEAKER_BACK_RIGHT: u32 = 0x20;
/// C `SPEAKER_SIDE_LEFT` (mmreg.h).
pub const SPEAKER_SIDE_LEFT: u32 = 0x200;
/// C `SPEAKER_SIDE_RIGHT` (mmreg.h).
pub const SPEAKER_SIDE_RIGHT: u32 = 0x400;

/// C `KSAUDIO_SPEAKER_STEREO` (ksmedia.h) = FL | FR.
pub const KSAUDIO_SPEAKER_STEREO: u32 = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
/// C `KSAUDIO_SPEAKER_2POINT1` (wasapi-output.h) = STEREO | LFE.
pub const KSAUDIO_SPEAKER_2POINT1: u32 = KSAUDIO_SPEAKER_STEREO | SPEAKER_LOW_FREQUENCY;
/// C `KSAUDIO_SPEAKER_SURROUND` (ksmedia.h) — the 4-channel main mask
/// (FL | FR | BL | BR). OBS maps it to `SPEAKERS_4POINT0`
/// (wasapi-output.c's switch) and back (win-wasapi's round-trip), which
/// pins the value; `KSAUDIO_SPEAKER_QUAD` is the same mask but is never
/// referenced by this backend.
pub const KSAUDIO_SPEAKER_SURROUND: u32 =
    SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT;
/// C `KSAUDIO_SPEAKER_4POINT1` (wasapi-output.h) = SURROUND | LFE.
pub const KSAUDIO_SPEAKER_4POINT1: u32 = KSAUDIO_SPEAKER_SURROUND | SPEAKER_LOW_FREQUENCY;
/// C `KSAUDIO_SPEAKER_5POINT1` (ksmedia.h) = FL | FR | FC | LFE | BL | BR.
pub const KSAUDIO_SPEAKER_5POINT1: u32 = SPEAKER_FRONT_LEFT
    | SPEAKER_FRONT_RIGHT
    | SPEAKER_FRONT_CENTER
    | SPEAKER_LOW_FREQUENCY
    | SPEAKER_BACK_LEFT
    | SPEAKER_BACK_RIGHT;
/// C `KSAUDIO_SPEAKER_7POINT1` (ksmedia.h) = 5.1 + SL | SR.
pub const KSAUDIO_SPEAKER_7POINT1: u32 =
    KSAUDIO_SPEAKER_5POINT1 | SPEAKER_SIDE_LEFT | SPEAKER_SIDE_RIGHT;

/// C `WAVE_FORMAT_EXTENSIBLE` (mmreg.h) — the `wFormatTag` whose
/// allocation carries `dwChannelMask` (Q-10's read gate).
pub const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

// ------------------------------------------------------- speaker layout

/// C `convert_speaker_layout` (S-065-R09): the KSAUDIO channel mask → the
/// OBS speaker layout; every other mask falls back to the raw
/// `(enum speaker_layout)channels` cast (see [`raw_cast_speaker_layout`]).
pub fn convert_speaker_layout(layout: u32, channels: u16) -> SpeakerLayout {
    match layout {
        KSAUDIO_SPEAKER_2POINT1 => SpeakerLayout::Point21,
        KSAUDIO_SPEAKER_SURROUND => SpeakerLayout::Point40,
        KSAUDIO_SPEAKER_4POINT1 => SpeakerLayout::Point41,
        KSAUDIO_SPEAKER_5POINT1 => SpeakerLayout::Point51,
        KSAUDIO_SPEAKER_7POINT1 => SpeakerLayout::Point71,
        _ => raw_cast_speaker_layout(channels),
    }
}

/// C's `(enum speaker_layout)channels` raw cast (the R09 fallback). The
/// `speaker_layout` enum skips 7 (`SPEAKERS_7POINT1 = 8` — the
/// media-enums pitfall), so channels 7 and ≥ 9 produce values with no
/// variant: `get_audio_channels` returns 0 for those (audio-io.h's
/// default branch) — the same 0-channel outcome as `SPEAKERS_UNKNOWN`,
/// which the port maps them to (the Rust enum cannot represent the
/// invalid variants; documented deviation — the S-065-R09 note: "S-013-R07
/// then turns unknown into 0 channels").
fn raw_cast_speaker_layout(channels: u16) -> SpeakerLayout {
    match channels {
        0 => SpeakerLayout::Unknown, // (enum)0 == SPEAKERS_UNKNOWN
        1 => SpeakerLayout::Mono,
        2 => SpeakerLayout::Stereo,
        3 => SpeakerLayout::Point21,
        4 => SpeakerLayout::Point40,
        5 => SpeakerLayout::Point41,
        6 => SpeakerLayout::Point51,
        8 => SpeakerLayout::Point71,
        // 7 and ≥ 9: invalid in the C (the enum skips 7) → 0 channels at
        // the resampler (above).
        _ => SpeakerLayout::Unknown,
    }
}

/// The Q-10-guarded channel-mask read (S-065 §6): the C casts
/// `GetMixFormat`'s result to `WAVEFORMATEXTENSIBLE` to read
/// `dwChannelMask` — for a plain `WAVEFORMATEX` (18 bytes) that reads
/// past the allocation (latent OOB). Required deviation: the mask is read
/// only when `wFormatTag == WAVE_FORMAT_EXTENSIBLE`; otherwise the
/// conversion falls back to the channels-only path (R09 default). The
/// guard cannot change extensible-format behaviour (the mask is read
/// there, exactly as the C reads it).
pub fn mix_format_speakers(
    w_format_tag: u16,
    dw_channel_mask: u32,
    n_channels: u16,
) -> SpeakerLayout {
    if w_format_tag == WAVE_FORMAT_EXTENSIBLE {
        convert_speaker_layout(dw_channel_mask, n_channels)
    } else {
        raw_cast_speaker_layout(n_channels)
    }
}

// -------------------------------------------------------- device ids

/// C `devices_match` (S-065-R06): do two device ids refer to the same
/// render endpoint?
///
/// `None` (C's `NULL`) on either side never matches. An argument equal to
/// `"default"` is replaced by the current default render endpoint id —
/// `resolve_default` (the WASAPI side: [`crate`]'s COM resolver, R05); a
/// resolution failure yields `""` (C: `*id = bzalloc(1)`). At most one
/// resolution runs per call (the C's shared `default_id` variable —
/// `get_default_id`'s `if (*p_id) return`), and every call resolves fresh
/// (no cache — R06). The comparison is `strcmp(id1, id2) == 0` — **no
/// `.monitor` suffix** (unlike PulseAudio, S-055 R34/Q-5): the WASAPI
/// endpoint is the render endpoint itself. Two `"default"` arguments
/// **always** match (with a default endpoint both resolve to its id;
/// without one both resolve to `""`).
pub fn devices_match(
    id1: Option<&str>,
    id2: Option<&str>,
    mut resolve_default: impl FnMut() -> String,
) -> bool {
    let (Some(id1), Some(id2)) = (id1, id2) else {
        return false;
    };
    // C: one `default_id` shared by both sides — the second "default"
    // resolution reuses the first result; the resolver runs at most once
    // per call (and only when a side is "default").
    let default_id = if id1 == "default" || id2 == "default" {
        Some(resolve_default())
    } else {
        None
    };
    fn resolve_id<'a>(s: &'a str, default_id: &'a Option<String>) -> &'a str {
        if s == "default" {
            default_id.as_deref().unwrap_or("")
        } else {
            s
        }
    }
    resolve_id(id1, &default_id) == resolve_id(id2, &default_id)
}
