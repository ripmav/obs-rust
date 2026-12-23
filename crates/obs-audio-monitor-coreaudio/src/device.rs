//! The pure device-id + format + buffer-size logic of the CoreAudio
//! backend (S-065-R21…R24, R23's virtual-device list) — portable on every
//! platform: the CoreAudio side that feeds it (the property queries, the
//! device enumeration) lives in the `#[cfg(target_os = "macos")]` modules.
//!
//! - [`devices_match`] — C `devices_match` (S-065-R22): the `"default"`
//!   resolution + the **name**-based comparison (Q-5 — two ids match iff
//!   their devices share a name; unlike WASAPI's id comparison).
//! - [`device_is_input`] + [`VIRTUAL_DEVICE_SUBSTRINGS`] — the
//!   `get_desktop_default_id` virtual-device heuristic (S-065-R23, Q-6:
//!   the hard-coded, case-insensitive substring list matched against the
//!   **uid** — kept verbatim).
//! - [`desktop_default_id`] — the `get_desktop_default_id` resolution
//!   rules (S-065-R23) as pure logic.
//! - [`asbd`] — the `AudioStreamBasicDescription` fields the queue init
//!   builds (S-065-R24/R24b: engine rate, float, packed, 32-bit).
//! - [`buffer_size`] / [`wait_size`] — the buffer arithmetic of
//!   S-065-R24 step 3 (the C's formula is binding; see the note there on
//!   the spec's "300 ms" gloss).

// ------------------------------------------------- virtual-device list (Q-6)

/// C `get_desktop_default_id`'s virtual-device list (S-065-R23, Q-6): the
/// hard-coded, **case-insensitive substring** set matched against the
/// device **uid** (not the name) — kept verbatim. A new virtual device not
/// on the list is treated as an "input" (the Q-6 quirk).
pub const VIRTUAL_DEVICE_SUBSTRINGS: [&str; 8] = [
    "soundflower",
    "wavtap",
    "soundsiphon",
    "ishowu",
    "blackhole",
    "loopback",
    "groundcontrol",
    "vbcable",
];

/// C `astrstri` (S-006): the case-insensitive substring search. The Q-6
/// list is pure ASCII, so the ASCII-only comparison below is equivalent to
/// C's `strcasestr` for every call this backend makes. `None` = not found
/// (C's NULL).
pub fn astrstri(haystack: &str, needle: &str) -> Option<usize> {
    let hay = haystack.as_bytes();
    let nee = needle.as_bytes();
    if nee.is_empty() {
        return Some(0);
    }
    if nee.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - nee.len()).find(|&i| hay[i..i + nee.len()].eq_ignore_ascii_case(nee))
}

/// C `device_is_input` (S-065-R23): `true` when the uid contains **none**
/// of the [`VIRTUAL_DEVICE_SUBSTRINGS`] — i.e. the device looks like real
/// hardware (and `get_desktop_default_id` treats it as an "input").
pub fn device_is_input(uid: &str) -> bool {
    !VIRTUAL_DEVICE_SUBSTRINGS
        .iter()
        .any(|substr| astrstri(uid, substr).is_some())
}

// ------------------------------------------------------ desktop default (R23)

/// The `get_desktop_default_id` resolution rules (S-065-R23) as pure
/// logic: the resolved system-default output uid (the C's
/// `alloc_default_id` result for `kAudioHardwarePropertyDefaultSystemOutputDevice`;
/// `None` = the property query or the uid resolution failed) is kept
/// **unless** it is an "input" ([`device_is_input`]) — in which case the
/// **first** device in system order whose uid contains one of the
/// [`VIRTUAL_DEVICE_SUBSTRINGS`] wins (`find_loopback_cb`).
///
/// C-aligned (coreaudio-enum-devices.c:212-225): the Q-6 fallback runs
/// only for a **resolved** device that `device_is_input` — the C's guard
/// is `if (*p_id && device_is_input(*p_id))`, and the whole block sits
/// inside `if (success(...))`. A missing resolution (`None`: the query
/// failed or the uid could not be resolved) therefore **never** reaches
/// the fallback; the C's `:224-225` `bzalloc(1)` yields the **empty
/// string** (S-065-R23: "Failure/no match: `*id =` empty string").
pub fn desktop_default_id<'a>(
    resolved: Option<&'a str>,
    devices: impl Iterator<Item = &'a str>,
) -> String {
    // C: `if (*p_id && device_is_input(*p_id))` — a NULL resolution skips
    // the Q-6 fallback entirely and falls through to `bzalloc(1)`.
    let Some(uid) = resolved else {
        return String::new();
    };
    if !device_is_input(uid) {
        return uid.to_owned();
    }
    // C: `enum_audio_devices(find_loopback_cb, p_id, false)` — the first
    // uid that is NOT an "input" (i.e. contains a virtual substring);
    // `find_loopback_cb` stops the enumeration with `false`.
    for uid in devices {
        if !device_is_input(uid) {
            return uid.to_owned();
        }
    }
    String::new()
}

// ------------------------------------------------------------- device match

/// C `devices_match` (S-065-R22): do two device ids refer to the same
/// endpoint?
///
/// `None` (C's `NULL`) on either side never matches. An argument equal to
/// `"default"` is replaced by the current default output device uid —
/// `resolve_default` (the CoreAudio side: [`crate`]'s
/// `kAudioHardwarePropertyDefaultOutputDevice` resolution, R21); a
/// resolution failure yields `""` (C: `*id = bzalloc(1)`). At most one
/// resolution runs per call (the C's shared `default_id` variable —
/// `get_default_id`'s `if (*p_id) return`), and every call resolves fresh
/// (no cache — R22).
///
/// Then — the **Q-5 quirk** — each resolved id is looked up by enumerating
/// **all** devices (`allow_inputs = true`) and capturing the **name** of
/// the first device whose uid equals the id (`name_of`); the match is
/// `name1 && name2 && strcmp(name1, name2) == 0` — matching is by
/// **name**, not id: two different devices sharing a name match, and a
/// renamed device stops matching its saved id. An id that matches no
/// device (`name_of` → `None`) never matches.
pub fn devices_match(
    id1: Option<&str>,
    id2: Option<&str>,
    mut resolve_default: impl FnMut() -> String,
    mut name_of: impl FnMut(&str) -> Option<String>,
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
    let id1 = resolve_id(id1, &default_id);
    let id2 = resolve_id(id2, &default_id);
    // C: `enum_device_name` captures the name of the device whose uid
    // equals the id; no match leaves `info.name` NULL.
    let name1 = name_of(id1);
    let name2 = name_of(id2);
    match (name1, name2) {
        (Some(name1), Some(name2)) => name1 == name2,
        _ => false,
    }
}

// ------------------------------------------------------ ASBD + buffer sizes

/// The `AudioStreamBasicDescription` fields of the queue init
/// (S-065-R24 step 2 / R24b): engine sample rate, Linear PCM, float +
/// packed, one frame per packet, 32-bit samples — the queue plays at the
/// **engine** rate (CoreAudio does any conversion to the hardware rate;
/// unlike WASAPI there is no resample to the device rate).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Asbd {
    /// C `mSampleRate` — `(Float64)info->samples_per_sec`.
    pub sample_rate: f64,
    /// C `mFormatID` — `kAudioFormatLinearPCM` (`'lpcm'`).
    pub format_id: u32,
    /// C `mFormatFlags` — `kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked`.
    pub format_flags: u32,
    /// C `mBytesPerPacket` — `sizeof(float) * channels`.
    pub bytes_per_packet: u32,
    /// C `mFramesPerPacket` — 1.
    pub frames_per_packet: u32,
    /// C `mBytesPerFrame` — `sizeof(float) * channels`.
    pub bytes_per_frame: u32,
    /// C `mChannelsPerFrame` — `channels` (engine channel count,
    /// S-013-R07 — an unknown layout yields 0 channels; the ASBD then
    /// describes a 0-channel format, as in C).
    pub channels_per_frame: u32,
    /// C `mBitsPerChannel` — `sizeof(float) * 8` = 32.
    pub bits_per_channel: u32,
}

/// C `kAudioFormatLinearPCM` (`'lpcm'`).
pub const AUDIO_FORMAT_LINEAR_PCM: u32 = 0x6C70636D;
/// C `kAudioFormatFlagIsFloat` (CAAudioProperties.h).
pub const AUDIO_FORMAT_FLAG_IS_FLOAT: u32 = 0x1;
/// C `kAudioFormatFlagIsPacked` (CAAudioProperties.h).
pub const AUDIO_FORMAT_FLAG_IS_PACKED: u32 = 0x8;

/// The init's ASBD (S-065-R24 step 2) for `channels` channels at
/// `sample_rate` Hz.
pub fn asbd(sample_rate: f64, channels: u32) -> Asbd {
    Asbd {
        sample_rate,
        format_id: AUDIO_FORMAT_LINEAR_PCM,
        format_flags: AUDIO_FORMAT_FLAG_IS_FLOAT | AUDIO_FORMAT_FLAG_IS_PACKED,
        bytes_per_packet: 4 * channels,
        frames_per_packet: 1,
        bytes_per_frame: 4 * channels,
        channels_per_frame: channels,
        bits_per_channel: 32,
    }
}

/// C `monitor->buffer_size = channels * sizeof(float) * rate / 100 * 3`
/// (S-065-R24 step 3): the left-associative C arithmetic
/// (`((channels * 4 * rate) / 100) * 3`) is kept exactly (integer
/// division before the ×3). NOTE: S-065-R24 glosses the result "300 ms"
/// (and `wait_size` "900 ms"); the pinned formula actually yields 30 ms
/// (90 ms) at 48 kHz stereo — the **formula** is the reference behaviour
/// and is what this port reproduces (the gloss is the spec's arithmetic
/// slip, flagged for the spec owner; the port does not "fix" it).
pub fn buffer_size(channels: u32, sample_rate: u32) -> usize {
    (u64::from(channels) * 4 * u64::from(sample_rate) / 100 * 3) as usize
}

/// C `monitor->wait_size = monitor->buffer_size * 3` (S-065-R24 step 3) —
/// the refill threshold that unpauses the queue (3 × `buffer_size`; the
/// spec's "900 ms" gloss carries the same slip as above).
pub fn wait_size(buffer_size: usize) -> usize {
    buffer_size * 3
}
