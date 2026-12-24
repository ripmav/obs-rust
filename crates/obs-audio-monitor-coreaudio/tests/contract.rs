//! The contract tests: the pure-logic surface of the CoreAudio backend
//! that runs on **every** platform — the `"default"` / name-based
//! device matching (S-065-R21/R22, Q-5), the virtual-device heuristic
//! (R23, Q-6), the ASBD + buffer-size arithmetic (R24) and the log-line
//! builders — plus the non-macOS stub semantics. The CoreAudio path
//! itself (enumeration, init, playback) is CI-verified: the macOS job
//! compiles it; no macOS hardware exists here, so the "play on macOS"
//! Done-when (S-065 §8) is the user's manual gate.
//!
//! The queue bookkeeping state machine (S-065-R26/R27/R28, D-1) has its
//! own file (`tests/buffering.rs`).

use obs_audio_monitor::MonitorBackend;
#[cfg(not(target_os = "macos"))]
use obs_audio_monitor_coreaudio::CoreAudioMonitor;
use obs_audio_monitor_coreaudio::{CoreAudioBackend, device, log};

/// A `Source` implementor for the trait forwarders on the stub platforms
/// (the trait's `create` takes the opaque marker — P2-15.1).
#[cfg(not(target_os = "macos"))]
struct StubSource;
#[cfg(not(target_os = "macos"))]
impl obs_audio_monitor::Source for StubSource {}

// ------------------------------------------------- stub backend semantics

#[cfg(not(target_os = "macos"))]
#[test]
fn stub_backend_is_unavailable_and_no_ops() {
    // The non-macOS stub mirrors the null backend (S-065-R01): no
    // monitoring backend on this platform.
    assert!(!CoreAudioBackend::is_available());
    assert!(!CoreAudioBackend::devices_match(None, None));
    assert!(!CoreAudioBackend::devices_match(
        Some("default"),
        Some("default")
    ));
    assert!(CoreAudioBackend::create(&StubSource).is_none());
    let mut monitor = CoreAudioMonitor;
    CoreAudioBackend::reset(&mut monitor, &StubSource);
    CoreAudioBackend::destroy(Some(&mut monitor));
    CoreAudioBackend::destroy(None);
    let mut calls = 0usize;
    CoreAudioBackend::enum_devices(&mut |_name, _id| {
        calls += 1;
        true
    });
    assert_eq!(calls, 0, "the stub backend must never deliver a device");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_backend_is_available() {
    // S-065-R17: `obs_audio_monitoring_available() -> true`. (The CoreAudio
    // paths are not driven here — the enumeration/init need the frameworks
    // + hardware; the macOS CI job compiles them, the tone test is the
    // manual gate.)
    assert!(CoreAudioBackend::is_available());
    // The trait's create forwarder reports the no-monitoring-device
    // failure until the engine port wires the real source type (the
    // P2-15.2/.3 precedent — the opaque `Source` marker cannot carry the
    // inputs).
    assert!(<CoreAudioBackend as MonitorBackend>::create(&Shim).is_none());
}

#[cfg(target_os = "macos")]
struct Shim;
#[cfg(target_os = "macos")]
impl obs_audio_monitor::Source for Shim {}

// ------------------------------------------------- devices_match (R21/R22)

/// R22: `None` (C's NULL) on either side never matches.
#[test]
fn devices_match_none_never_matches() {
    let mut resolutions = 0;
    assert!(!device::devices_match(
        None,
        Some("uid"),
        || {
            resolutions += 1;
            String::new()
        },
        |_| None
    ));
    assert!(!device::devices_match(
        Some("uid"),
        None,
        || {
            resolutions += 1;
            String::new()
        },
        |_| None
    ));
    assert_eq!(resolutions, 0, "no resolution without a \"default\" side");
}

/// R21/R22: two `"default"` arguments **always** match (with a default
/// endpoint both resolve to its uid; without one both resolve to `""` and
/// the name lookup of `""` fails identically on both sides — the C's
/// `name1 && name2` gate, or a matching name if a device had an empty uid,
/// which CoreAudio never produces).
#[test]
fn devices_match_default_always_matches_itself() {
    // With a resolvable default: both sides resolve to the same uid →
    // the same name → match.
    assert!(device::devices_match(
        Some("default"),
        Some("default"),
        || "uid-a".to_owned(),
        |uid| (uid == "uid-a").then(|| "Device A".to_owned())
    ));
    // Without a default endpoint: both resolve to "" → no device has that
    // uid → both names NULL → false (the C's `bzalloc(1)` outcome).
    assert!(!device::devices_match(
        Some("default"),
        Some("default"),
        String::new,
        |_| None
    ));
    // "default" vs a different uid: no match.
    assert!(!device::devices_match(
        Some("default"),
        Some("uid-b"),
        || "uid-a".to_owned(),
        |uid| (uid == "uid-a").then(|| "Device A".to_owned()),
    ));
}

/// R22: the resolver runs **at most once** per call (the C's shared
/// `default_id` — `get_default_id`'s `if (*p_id) return`) and only when a
/// side is `"default"`; every call resolves fresh (no cache — R22).
#[test]
fn devices_match_resolves_default_at_most_once_per_call() {
    let resolutions = std::cell::Cell::new(0u32);
    let mut resolve = || {
        resolutions.set(resolutions.get() + 1);
        "uid-a".to_owned()
    };
    // Both sides "default" → one resolution (the C's shared `default_id`).
    let name_of = |uid: &str| (uid == "uid-a").then(|| "Device A".to_owned());
    assert!(device::devices_match(
        Some("default"),
        Some("default"),
        &mut resolve,
        name_of
    ));
    assert_eq!(resolutions.get(), 1);
    // Neither side "default" → none.
    let name_of = |uid: &str| (uid == "uid-a").then(|| "Device A".to_owned());
    assert!(!device::devices_match(
        Some("uid-a"),
        Some("uid-b"),
        &mut resolve,
        name_of
    ));
    assert_eq!(resolutions.get(), 1);
    // A fresh call with a "default" side → resolves again (no cache).
    let name_of = |uid: &str| (uid == "uid-a").then(|| "Device A".to_owned());
    assert!(device::devices_match(
        Some("default"),
        Some("uid-a"),
        &mut resolve,
        name_of
    ));
    assert_eq!(resolutions.get(), 2);
}

/// Q-5: matching is by **name**, not id — two different uids sharing a
/// name match; the same uid always matches itself; an unknown uid never
/// matches (its name is NULL).
#[test]
fn devices_match_compares_names_not_ids() {
    let none = String::new;
    // Two different devices sharing a name → match (the Q-5 quirk: kept).
    assert!(device::devices_match(
        Some("uid-a"),
        Some("uid-b"),
        none,
        |uid| match uid {
            "uid-a" => Some("Realtek Software".to_owned()),
            "uid-b" => Some("Realtek Software".to_owned()),
            _ => None,
        }
    ));
    // Different names → no match.
    assert!(!device::devices_match(
        Some("uid-a"),
        Some("uid-b"),
        none,
        |uid| match uid {
            "uid-a" => Some("Device A".to_owned()),
            "uid-b" => Some("Device B".to_owned()),
            _ => None,
        }
    ));
    // An id that matches no device → NULL name → false.
    assert!(!device::devices_match(
        Some("uid-gone"),
        Some("uid-a"),
        none,
        |uid| (uid == "uid-a").then(|| "Device A".to_owned())
    ));
    // The empty resolved default ("no default endpoint") matches nothing.
    assert!(!device::devices_match(
        Some(""),
        Some("uid-a"),
        none,
        |uid| (uid == "uid-a").then(|| "Device A".to_owned())
    ));
}

// ------------------------------------------- virtual-device list (R23/Q-6)

/// Q-6: the list is kept **verbatim** — the eight substrings, in the
/// C's order.
#[test]
fn virtual_device_list_is_verbatim() {
    assert_eq!(
        device::VIRTUAL_DEVICE_SUBSTRINGS,
        [
            "soundflower",
            "wavtap",
            "soundsiphon",
            "ishowu",
            "blackhole",
            "loopback",
            "groundcontrol",
            "vbcable",
        ]
    );
}

/// R23/Q-6: `device_is_input` — true when the uid contains **none** of
/// the substrings; the match is case-insensitive (C `astrstri`, S-006)
/// and a **substring** match anywhere in the uid (not a prefix/suffix
/// rule).
#[test]
fn device_is_input_matches_the_list_case_insensitively() {
    // A plain hardware uid → "input" (no virtual substring).
    assert!(device::device_is_input("BuiltInOutput:1"));
    // Each substring, in any case and at any position → not an "input".
    for substr in device::VIRTUAL_DEVICE_SUBSTRINGS {
        assert!(!device::device_is_input(&format!(
            "com.apple.{substr}.Audio"
        )));
        assert!(!device::device_is_input(&substr.to_uppercase()));
        assert!(!device::device_is_input(&format!("x{substr}y")));
    }
    // Near-misses stay hardware.
    assert!(device::device_is_input("soundflowr"));
    assert!(device::device_is_input("vbcabl"));
    // Empty uid → no substring found → "input" (astrstri of an empty
    // haystack finds nothing).
    assert!(device::device_is_input(""));
}

/// `astrstri` (S-006) — the case-insensitive substring search the Q-6
/// match rides on.
#[test]
fn astrstri_is_case_insensitive_substring() {
    assert_eq!(device::astrstri("Hello World", "world"), Some(6));
    assert_eq!(device::astrstri("Hello World", "HELLO"), Some(0));
    assert_eq!(device::astrstri("Hello World", "xyz"), None);
    assert_eq!(device::astrstri("Hello", "Hello World"), None);
}

/// R23: `desktop_default_id` — the resolved system-default uid is kept
/// unless it is an "input"; then the **first** device in system order
/// whose uid contains a virtual substring wins; a missing resolution or
/// no match → the empty string (C's `bzalloc(1)` — the Q-6 fallback is
/// guarded by `if (*p_id && device_is_input(*p_id))`, so a NULL
/// resolution never reaches it).
#[test]
fn desktop_default_id_resolution_rules() {
    let devices = ["BuiltInOutput:1", "com.blackhole.2ch", "Soundflower 2ch"];
    // A virtual (loopback) default → kept as is (it is NOT an "input").
    assert_eq!(
        device::desktop_default_id(Some("com.blackhole.2ch"), devices.iter().copied()),
        "com.blackhole.2ch"
    );
    // A hardware default IS an "input" (R23/Q-6's heuristic) → the first
    // virtual device in system order replaces it.
    assert_eq!(
        device::desktop_default_id(Some("BuiltInOutput:1"), devices.iter().copied()),
        "com.blackhole.2ch"
    );
    // No resolution (the query or the uid resolution failed) → the empty
    // string: the C's Q-6 fallback is guarded by `if (*p_id && …)`, so
    // the NULL resolution skips it (coreaudio-enum-devices.c:217) and
    // `:224-225` yields `bzalloc(1)` — NOT the first virtual device.
    assert_eq!(
        device::desktop_default_id(None, devices.iter().copied()),
        ""
    );
    // No virtual device anywhere → the empty string (C's `bzalloc(1)`).
    assert_eq!(
        device::desktop_default_id(Some("BuiltInOutput:1"), ["BuiltInOutput:1"].iter().copied()),
        ""
    );
}

// --------------------------------------------------- ASBD + buffers (R24)

/// R24/R24b: the ASBD fields — engine rate, Linear PCM, float | packed,
/// one frame per packet, 32-bit; the byte fields are `4 * channels`.
#[test]
fn asbd_fields_match_s065_r24b() {
    let asbd = device::asbd(48_000.0, 2);
    assert_eq!(asbd.sample_rate, 48_000.0);
    assert_eq!(asbd.format_id, device::AUDIO_FORMAT_LINEAR_PCM);
    assert_eq!(
        asbd.format_flags,
        device::AUDIO_FORMAT_FLAG_IS_FLOAT | device::AUDIO_FORMAT_FLAG_IS_PACKED
    );
    assert_eq!(asbd.bytes_per_packet, 8);
    assert_eq!(asbd.frames_per_packet, 1);
    assert_eq!(asbd.bytes_per_frame, 8);
    assert_eq!(asbd.channels_per_frame, 2);
    assert_eq!(asbd.bits_per_channel, 32);
    // The 0-channel outcome (S-013-R07: an unknown layout → 0 channels;
    // the ASBD then describes a 0-channel format, as in C).
    let asbd = device::asbd(44_100.0, 0);
    assert_eq!(asbd.bytes_per_frame, 0);
    assert_eq!(asbd.channels_per_frame, 0);
    assert_eq!(asbd.sample_rate, 44_100.0);
}

/// R24 step 3: `buffer_size = channels * 4 * rate / 100 * 3` (the
/// left-associative C arithmetic — integer division BEFORE the ×3) and
/// `wait_size = 3 * buffer_size`.
#[test]
fn buffer_size_arithmetic_matches_c() {
    // The pinned C formula `channels * 4 * rate / 100 * 3` — NOTE: the
    // spec's "(300 ms)" gloss is an arithmetic slip (the formula yields
    // 30 ms at 48 kHz stereo); the FORMULA is the reference behaviour
    // (flagged in the report + the `device::buffer_size` docs).
    // 48 kHz stereo: 2*4*48000/100*3 = 11 520 bytes.
    assert_eq!(device::buffer_size(2, 48_000), 11_520);
    // 44.1 kHz stereo: 2*4*44100/100*3 = 10 584.
    assert_eq!(device::buffer_size(2, 44_100), 10_584);
    // Mono 48 kHz: 5 760.
    assert_eq!(device::buffer_size(1, 48_000), 5_760);
    // 0 channels (S-013-R07's unknown layout): 0.
    assert_eq!(device::buffer_size(0, 48_000), 0);
    // The division-before-multiply order is observable: rate=49 →
    // (1*4*49)/100*3 = 1*3 = 3, not the wrong order's 4*49*3/100 = 5.
    assert_eq!(device::buffer_size(1, 49), 3);
    // wait_size = 3 × buffer_size.
    assert_eq!(device::wait_size(11_520), 34_560);
}

// ------------------------------------------------------------ log lines

/// mac-helpers.h `success(stat, call)`: `'%s: %s failed: %d'` — the
/// `OSStatus` prints as a signed `%d` (negative codes keep their minus).
#[test]
fn failure_line_matches_the_success_macro() {
    assert_eq!(
        log::failure_line("audio_monitor_init", "start", -10_868),
        "audio_monitor_init: start failed: -10868"
    );
    assert_eq!(
        log::failure_line("enum_audio_devices", "get data", 0),
        "enum_audio_devices: get data failed: 0"
    );
}

/// R21/R23: the `success(stat, "AudioObjectGetPropertyData")` failure
/// lines — mac-helpers.h:13 expands `__FUNCTION__` to the **enclosing**
/// function name (coreaudio-enum-devices.c:120 `get_default_id`, :212
/// `get_desktop_default_id`), so the func field is the C function name
/// and the call name is the second `%s` — NOT
/// `AudioObjectGetPropertyData: AudioObjectGetPropertyData …`.
#[test]
fn get_data_failure_lines_carry_the_enclosing_function_name() {
    assert_eq!(
        log::failure_line("get_default_id", "AudioObjectGetPropertyData", -10_868),
        "get_default_id: AudioObjectGetPropertyData failed: -10868"
    );
    assert_eq!(
        log::failure_line("get_desktop_default_id", "AudioObjectGetPropertyData", -50),
        "get_desktop_default_id: AudioObjectGetPropertyData failed: -50"
    );
}

/// Q-8: the `AudioQueueNewOutput` failure line's `call` argument is the
/// descriptor variable name, not a call name — byte-exact.
#[test]
fn q8_descriptor_log_text_is_kept() {
    assert_eq!(
        log::failure_line("audio_monitor_init", "AudioStreamBasicDescription", -50),
        "audio_monitor_init: AudioStreamBasicDescription failed: -50"
    );
}

/// The explicit `blog("%s: %s", __FUNCTION__, <text>)` lines of the
/// backend (R18's conversion failures, R24's mutex/resampler lines, R27's
/// enqueue line) — `'<func>: <text>'`.
#[test]
fn plain_lines_match_the_explicit_blogs() {
    assert_eq!(
        log::plain_line("obs_enum_audio_monitoring_device", "failed to convert name"),
        "obs_enum_audio_monitoring_device: failed to convert name"
    );
    assert_eq!(
        log::plain_line("audio_monitor_init", "Failed to create resampler"),
        "audio_monitor_init: Failed to create resampler"
    );
    assert_eq!(
        log::plain_line("fill_buffer", "Failed to enqueue buffer"),
        "fill_buffer: Failed to enqueue buffer"
    );
}
