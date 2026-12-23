//! The contract tests: the pure-logic surface of the WASAPI backend that
//! runs on **every** platform — device-id matching (S-065-R05/R06), the
//! format/speaker negotiation tables (R09 + the Q-10 guard), the §4.6
//! normative log lines — plus the non-Windows stub semantics. The COM path
//! itself (enumeration, init, playback) is CI-verified: the windows job
//! compiles it; no Windows hardware exists here, so the "plays a tone"
//! Done-when (S-065 §8) is the user's manual gate.
//!
//! The A/V delay state machine (S-065-R10a) has its own file
//! (`tests/delay.rs`).

use obs_audio_monitor::MonitorBackend;
#[cfg(not(windows))]
use obs_audio_monitor_wasapi::WasapiMonitor;
use obs_audio_monitor_wasapi::{WasapiBackend, device, log};

/// A `Source` implementor for the trait forwarders on the stub platforms
/// (the trait's `create` takes the opaque marker — P2-15.1).
#[cfg(not(windows))]
struct StubSource;
#[cfg(not(windows))]
impl obs_audio_monitor::Source for StubSource {}

// ------------------------------------------------- stub backend semantics

#[cfg(not(windows))]
#[test]
fn stub_backend_is_unavailable_and_no_ops() {
    // The non-Windows stub mirrors the null backend (S-065-R01): no
    // monitoring backend on this platform.
    assert!(!WasapiBackend::is_available());
    assert!(!WasapiBackend::devices_match(None, None));
    assert!(!WasapiBackend::devices_match(
        Some("default"),
        Some("default")
    ));
    assert!(WasapiBackend::create(&StubSource).is_none());
    let mut monitor = WasapiMonitor;
    WasapiBackend::reset(&mut monitor, &StubSource);
    WasapiBackend::destroy(Some(&mut monitor));
    WasapiBackend::destroy(None);
    let mut calls = 0usize;
    WasapiBackend::enum_devices(&mut |_name, _id| {
        calls += 1;
        true
    });
    assert_eq!(calls, 0, "the stub backend must never deliver a device");
}

#[cfg(windows)]
#[test]
fn windows_backend_is_available() {
    // S-065-R02: `obs_audio_monitoring_available() -> true`. (The COM
    // paths are not driven here — the enumeration/init need COM + hardware;
    // the windows CI job compiles them, the tone test is the manual gate.)
    assert!(WasapiBackend::is_available());
    // The trait's create forwarder reports the no-monitoring-device failure
    // until the engine port wires the real source type (the P2-15.2
    // precedent — the opaque `Source` marker cannot carry the inputs). The
    // fully-qualified path is needed: the inherent `create` (the
    // source-driven lifecycle) shadows the trait method by name.
    assert!(<WasapiBackend as MonitorBackend>::create(&SourceStateShim).is_none());
}

#[cfg(windows)]
struct SourceStateShim;
#[cfg(windows)]
impl obs_audio_monitor::Source for SourceStateShim {}

// ------------------------------------------------ vtable slot pin (Windows)

#[cfg(windows)]
#[test]
fn vtable_field_order_pins_idl_slots() {
    // Bug-round-1 pin (P2-15.3, mappings corrected in bug round 2): the SDK
    // interface method order per **winapi-0.3.9** (SDK-derived; COM vtables
    // are frozen since Vista) — src/um/mmdeviceapi.rs:121/140/156,
    // src/um/audioclient.rs:70/112, src/um/propsys.rs:14 — pinned via
    // `core::offset_of!`. Every field is one function pointer, so field N
    // of a vtable struct sits at slot * size_of::<*mut c_void>() — a
    // swapped declaration is silent UB at runtime and the compiler cannot
    // catch it; this test can. (Round 1 pinned the WRONG enumerator +
    // PropertyStore mappings — GetDevice@4/Enum@5 and GetValue@3 — from a
    // recalled IDL order; winapi says Enum@3/Default@4/GetDevice@5 and
    // GetCount@3/GetAt@4/GetValue@5.) This cannot run on the Linux/macOS
    // CI hosts (windows-gated) — the windows CI job runs it; that is the
    // pin.
    use core::ffi::c_void;
    use core::mem::{offset_of, size_of};
    use obs_audio_monitor_wasapi::ffi::*;

    const P: usize = size_of::<*mut c_void>();

    // IUnknown's three slots — the vtable prefix of every interface.
    assert_eq!(offset_of!(UnknownVtable, query_interface), 0);
    assert_eq!(offset_of!(UnknownVtable, add_ref), P);
    assert_eq!(offset_of!(UnknownVtable, release), 2 * P);

    // IMMDeviceEnumerator (winapi mmdeviceapi.rs:156): EnumAudioEndpoints@3,
    // GetDefaultAudioEndpoint@4, GetDevice@5 — the round-1/round-2 bug
    // lived here (round 1 "swapped" the original Default@3/Enum@4/
    // GetDevice@5 into GetDefault@3/GetDevice@4/Enum@5 — both wrong
    // against winapi).
    assert_eq!(
        offset_of!(ImmDeviceEnumeratorVtable, enum_audio_endpoints),
        3 * P
    );
    assert_eq!(
        offset_of!(ImmDeviceEnumeratorVtable, get_default_audio_endpoint),
        4 * P
    );
    assert_eq!(offset_of!(ImmDeviceEnumeratorVtable, get_device), 5 * P);

    // IMMDevice (winapi mmdeviceapi.rs:121): Activate@3, OpenPropertyStore@4,
    // GetId@5.
    assert_eq!(offset_of!(ImmDeviceVtable, activate), 3 * P);
    assert_eq!(offset_of!(ImmDeviceVtable, open_property_store), 4 * P);
    assert_eq!(offset_of!(ImmDeviceVtable, get_id), 5 * P);

    // IMMDeviceCollection (winapi mmdeviceapi.rs:140): GetCount@3, Item@4.
    assert_eq!(offset_of!(ImmDeviceCollectionVtable, get_count), 3 * P);
    assert_eq!(offset_of!(ImmDeviceCollectionVtable, item), 4 * P);

    // IAudioClient (winapi audioclient.rs:70): Initialize@3 … GetService@14.
    assert_eq!(offset_of!(AudioClientVtable, initialize), 3 * P);
    assert_eq!(offset_of!(AudioClientVtable, get_buffer_size), 4 * P);
    assert_eq!(offset_of!(AudioClientVtable, get_stream_latency), 5 * P);
    assert_eq!(offset_of!(AudioClientVtable, get_current_padding), 6 * P);
    assert_eq!(offset_of!(AudioClientVtable, is_format_supported), 7 * P);
    assert_eq!(offset_of!(AudioClientVtable, get_mix_format), 8 * P);
    assert_eq!(offset_of!(AudioClientVtable, get_device_period), 9 * P);
    assert_eq!(offset_of!(AudioClientVtable, start), 10 * P);
    assert_eq!(offset_of!(AudioClientVtable, stop), 11 * P);
    assert_eq!(offset_of!(AudioClientVtable, reset), 12 * P);
    assert_eq!(offset_of!(AudioClientVtable, set_event_handle), 13 * P);
    assert_eq!(offset_of!(AudioClientVtable, get_service), 14 * P);

    // IAudioRenderClient (winapi audioclient.rs:112): GetBuffer@3,
    // ReleaseBuffer@4.
    assert_eq!(offset_of!(AudioRenderClientVtable, get_buffer), 3 * P);
    assert_eq!(offset_of!(AudioRenderClientVtable, release_buffer), 4 * P);

    // IPropertyStore (winapi propsys.rs:14): GetCount@3, GetAt@4,
    // GetValue@5 — round 1 declared GetValue@3 (wrong: the real slot 3 is
    // GetCount; a GetValue-signature call through it = UB). GetCount/GetAt
    // are declared (never called) so GetValue sits at slot 5.
    assert_eq!(offset_of!(PropertyStoreVtable, get_count), 3 * P);
    assert_eq!(offset_of!(PropertyStoreVtable, get_at), 4 * P);
    assert_eq!(offset_of!(PropertyStoreVtable, get_value), 5 * P);
}

// ------------------------------------------------ device-id matching

#[test]
fn devices_match_none_never_matches() {
    // R06: false if either id is NULL.
    assert!(!device::devices_match(None, None, || "ep".into()));
    assert!(!device::devices_match(Some("a"), None, || "ep".into()));
    assert!(!device::devices_match(None, Some("a"), || "ep".into()));
}

#[test]
fn devices_match_default_always_matches_itself() {
    // R06: two "default" arguments ALWAYS match — with a default endpoint
    // both resolve to its id; without one both resolve to "".
    assert!(device::devices_match(
        Some("default"),
        Some("default"),
        || "{default endpoint}".into()
    ));
    assert!(device::devices_match(
        Some("default"),
        Some("default"),
        String::new
    ));
    // A non-empty resolution still matches (both sides resolve identically).
    assert!(device::devices_match(
        Some("default"),
        Some("{default endpoint}"),
        || "{default endpoint}".into()
    ));
    // ...and a different id does not.
    assert!(!device::devices_match(
        Some("default"),
        Some("other"),
        || "{default endpoint}".into()
    ));
}

#[test]
fn devices_match_resolves_default_at_most_once_per_call() {
    // C: one `default_id` shared by both sides — at most one resolution per
    // devices_match call (get_default_id's `if (*p_id) return`), fresh per
    // call (no cache — R06).
    let calls = std::cell::Cell::new(0u32);
    let resolve = || {
        calls.set(calls.get() + 1);
        "{default endpoint}".to_owned()
    };
    assert!(device::devices_match(
        Some("default"),
        Some("default"),
        resolve
    ));
    assert_eq!(calls.get(), 1);
    // A second call resolves fresh (no cache).
    assert!(device::devices_match(
        Some("default"),
        Some("default"),
        resolve
    ));
    assert_eq!(calls.get(), 2);
    // No "default" side → no resolution at all.
    calls.set(0);
    assert!(device::devices_match(Some("a"), Some("a"), resolve));
    assert_eq!(calls.get(), 0);
}

#[test]
fn devices_match_compares_ids_directly() {
    // R06: no `.monitor` suffix (unlike PulseAudio, S-055 R34/Q-5) — the
    // WASAPI endpoint is the render endpoint itself.
    assert!(device::devices_match(
        Some("{endpoint}"),
        Some("{endpoint}"),
        String::new
    ));
    assert!(!device::devices_match(
        Some("{endpoint}"),
        Some("{endpoint}.monitor"),
        String::new
    ));
    // The empty id compares as-is (Q-4's "" resolution shape).
    assert!(device::devices_match(Some(""), Some(""), String::new));
}

// ------------------------------------------------ speaker layout (R09/Q-10)

#[test]
fn convert_speaker_layout_table() {
    use obs_audio_monitor_wasapi::device::*;
    use obs_media_io::enums::SpeakerLayout;
    assert_eq!(
        convert_speaker_layout(KSAUDIO_SPEAKER_2POINT1, 3),
        SpeakerLayout::Point21
    );
    assert_eq!(
        convert_speaker_layout(KSAUDIO_SPEAKER_SURROUND, 4),
        SpeakerLayout::Point40
    );
    assert_eq!(
        convert_speaker_layout(KSAUDIO_SPEAKER_4POINT1, 5),
        SpeakerLayout::Point41
    );
    assert_eq!(
        convert_speaker_layout(KSAUDIO_SPEAKER_5POINT1, 6),
        SpeakerLayout::Point51
    );
    assert_eq!(
        convert_speaker_layout(KSAUDIO_SPEAKER_7POINT1, 8),
        SpeakerLayout::Point71
    );
    // The mask constants themselves (the C's definitions — wasapi-output.h
    // + ksmedia.h composed from the mmreg.h SPEAKER_* bits).
    assert_eq!(KSAUDIO_SPEAKER_2POINT1, 0x0B); // STEREO | LFE
    assert_eq!(KSAUDIO_SPEAKER_SURROUND, 0x33); // FL | FR | BL | BR
    assert_eq!(KSAUDIO_SPEAKER_4POINT1, 0x3B); // SURROUND | LFE
    assert_eq!(KSAUDIO_SPEAKER_5POINT1, 0x3F); // FL | FR | FC | LFE | BL | BR
    assert_eq!(KSAUDIO_SPEAKER_7POINT1, 0x63F); // 5.1 + SL | SR
}

#[test]
fn convert_speaker_layout_falls_back_to_the_channels_cast() {
    use obs_audio_monitor_wasapi::device::*;
    use obs_media_io::enums::SpeakerLayout;
    // R09: every other mask → (enum speaker_layout)channels.
    assert_eq!(convert_speaker_layout(0, 2), SpeakerLayout::Stereo);
    assert_eq!(convert_speaker_layout(0x1234, 6), SpeakerLayout::Point51);
    // The enum skips 7 (SPEAKERS_7POINT1 = 8): the C's raw cast yields
    // values with no variant (7, 9+) — get_audio_channels returns 0 for
    // those (the same outcome as SPEAKERS_UNKNOWN, which the port maps
    // them to — the documented deviation).
    assert_eq!(convert_speaker_layout(0, 7), SpeakerLayout::Unknown);
    assert_eq!(convert_speaker_layout(0, 9), SpeakerLayout::Unknown);
    assert_eq!(convert_speaker_layout(0, 0), SpeakerLayout::Unknown);
    assert_eq!(convert_speaker_layout(0, 8), SpeakerLayout::Point71);
}

#[test]
fn q10_channel_mask_read_is_gated_on_extensible() {
    use obs_audio_monitor_wasapi::device::*;
    use obs_media_io::enums::SpeakerLayout;
    // Q-10: the mask is read only for WAVE_FORMAT_EXTENSIBLE; a plain
    // WAVEFORMATEX falls back to the channels-only conversion (the C's
    // unconditional cast would read past the allocation).
    assert_eq!(
        mix_format_speakers(WAVE_FORMAT_EXTENSIBLE, KSAUDIO_SPEAKER_5POINT1, 6),
        SpeakerLayout::Point51
    );
    // A plain format: the mask is ignored (garbage here) — channels-only.
    assert_eq!(
        mix_format_speakers(0x0001, KSAUDIO_SPEAKER_7POINT1, 2),
        SpeakerLayout::Stereo
    );
    assert_eq!(mix_format_speakers(0x0001, 0, 6), SpeakerLayout::Point51);
    // An extensible format with an unknown mask still falls back to the
    // channels cast (R09 default).
    assert_eq!(
        mix_format_speakers(WAVE_FORMAT_EXTENSIBLE, 0x1234, 2),
        SpeakerLayout::Stereo
    );
}

// ------------------------------------------------ §4.6 log lines

#[test]
fn init_error_lines_match_s065_46() {
    use log::InitError;
    // The normative lines (S-065 §4.6) — the text without the source
    // prefix. `%08lX` renders the HRESULT as 8 uppercase hex digits; a
    // negative HRESULT prints its two's-complement bit pattern.
    assert_eq!(
        InitError::NoDeviceId.text(),
        "audio_monitor_init: No device ID set"
    );
    assert_eq!(
        InitError::CreateEnumerator(0x8007_0005u32 as i32).text(),
        "audio_monitor_init_wasapi: Failed to create IMMDeviceEnumerator: 80070005"
    );
    assert_eq!(
        InitError::GetDevice(0x8007_0057u32 as i32).text(),
        "audio_monitor_init_wasapi: Failed to get device: 80070057"
    );
    assert_eq!(
        InitError::ActivateDevice(-1).text(),
        "audio_monitor_init_wasapi: Failed to activate device: FFFFFFFF"
    );
    assert_eq!(
        InitError::GetMixFormat(0).text(),
        "audio_monitor_init_wasapi: Failed to get mix format: 00000000"
    );
    assert_eq!(
        InitError::Initialize(-2).text(),
        "audio_monitor_init_wasapi: Failed to initialize: FFFFFFFE"
    );
    assert_eq!(
        InitError::GetBufferSize(0x8007_000Eu32 as i32).text(),
        "audio_monitor_init_wasapi: Failed to get buffer size: 8007000E"
    );
    assert_eq!(
        InitError::GetRenderClient(-3).text(),
        "audio_monitor_init_wasapi: Failed to get IAudioRenderClient: FFFFFFFD"
    );
    assert_eq!(
        InitError::Start(0x8007_000Au32 as i32).text(),
        "audio_monitor_init_wasapi: Failed to start audio: 8007000A"
    );
}

#[test]
fn log_lines_carry_the_source_prefix() {
    // R08: every line is prefixed `[audio monitoring: '<source name>'] `.
    assert_eq!(
        format!(
            "{}{}",
            log::prefix("src"),
            log::InitError::NoDeviceId.text()
        ),
        "[audio monitoring: 'src'] audio_monitor_init: No device ID set"
    );
}
