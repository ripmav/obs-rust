# Test matrix: obs-audio-monitor-wasapi contract (P2-15.3)

- Test files: `crates/obs-audio-monitor-wasapi/tests/contract.rs`
- Task: P2-15.3
- Golden files: none (expected values are the **normative literals** from
  S-065 §4.6 (the log lines) + the C constants of
  `libobs/audio-monitoring/win32/wasapi-output.c` / `wasapi-output.h` —
  there are no conformance vectors for this backend yet, S-065 §8)

Spec: S-065 §4.1 (enumeration/availability), §4.3 (init — the R09
negotiation table), §4.6 (log lines), §6 (the Q-10 quirk). Crate:
`crates/obs-audio-monitor-wasapi`. The contract tests pin the pure-logic
surface that runs on **every** platform (the id-matching rules, the
speaker-layout negotiation table + the Q-10 guard, the §4.6 line builders)
plus the non-Windows stub semantics. The COM path itself (enumeration,
init, playback) is CI-verified — the windows job compiles it; no Windows
hardware exists here, so the "plays a tone" Done-when (S-065 §8) is the
user's manual gate.

## `tests/contract.rs` (integration, pure logic + stub)

| Case                                                     | Input                                                                                                    | Expected                                                                                                                                                                                                                                     | Platforms                                     | Status |
| -------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------- | ------ |
| `stub_backend_is_unavailable_and_no_ops`                 | the non-Windows stub: `is_available` / `enum_devices` / `devices_match` / `create` / `reset` / `destroy` | available `false`; nothing delivered; no match; `None` / no-ops (the null backend's shape, S-065-R01)                                                                                                                                        | Linux, macOS (skip on Windows — backend real) | pass   |
| `windows_backend_is_available`                           | `WasapiBackend::is_available()` + the trait `create` forwarder                                           | `true` (S-065-R02); the trait forwarder reports `None` until the engine port wires the real source type (the P2-15.2 precedent)                                                                                                              | Windows (skip elsewhere)                      | pass   |
| `devices_match_none_never_matches`                       | `None` on either side                                                                                    | `false` (R06: false if either id is NULL)                                                                                                                                                                                                    | Linux, Windows, macOS                         | pass   |
| `devices_match_default_always_matches_itself`            | two `"default"` args; `"default"` vs a resolved / different id                                           | always match (both resolve identically — with a default endpoint to its id, without to `""`); a different id does not match                                                                                                                  | Linux, Windows, macOS                         | pass   |
| `devices_match_resolves_default_at_most_once_per_call`   | `"default"` on both sides, then on neither; resolver call counter                                        | at most one resolution per call (the C's shared `default_id` — `get_default_id`'s `if (*p_id) return`), fresh per call (no cache — R06); none when no side is `"default"`                                                                    | Linux, Windows, macOS                         | pass   |
| `devices_match_compares_ids_directly`                    | equal / `.monitor`-suffixed / empty ids                                                                  | direct `strcmp` equality — **no `.monitor` suffix** (unlike PulseAudio, S-055 R34/Q-5; the WASAPI endpoint is the render endpoint itself, R06)                                                                                               | Linux, Windows, macOS                         | pass   |
| `convert_speaker_layout_table`                           | the five KSAUDIO masks (R09)                                                                             | 2POINT1→Point21, SURROUND→Point40, 4POINT1→Point41, 5POINT1→Point51, 7POINT1→Point71; the mask constants pin the C's values (0xB / 0x33 / 0x3B / 0x3F / 0x63F)                                                                               | Linux, Windows, macOS                         | pass   |
| `convert_speaker_layout_falls_back_to_the_channels_cast` | unknown masks + channel counts 0/2/6/7/8/9                                                               | every other mask → `(enum speaker_layout)channels`; the enum skips 7 (SPEAKERS_7POINT1 = 8): 7 and ≥9 are invalid in the C → the port maps them to Unknown (the same 0-channel resampler outcome — the documented deviation, S-065-R09 note) | Linux, Windows, macOS                         | pass   |
| `q10_channel_mask_read_is_gated_on_extensible`           | extensible vs plain `wFormatTag`, garbage masks                                                          | the mask is read only for WAVE_FORMAT_EXTENSIBLE; a plain WAVEFORMATEX falls back to the channels-only conversion (the C's unconditional cast would read past the allocation — S-065 §6 Q-10)                                                | Linux, Windows, macOS                         | pass   |
| `init_error_lines_match_s065_46`                         | every init failure variant + a negative HRESULT                                                          | the §4.6 normative texts, byte-exact (`%08lX` = 8 uppercase hex digits; a negative HRESULT prints its two's-complement bit pattern — `FFFFFFFF`)                                                                                             | Linux, Windows, macOS                         | pass   |
| `log_lines_carry_the_source_prefix`                      | `prefix(source) + NoDeviceId.text()`                                                                     | `[audio monitoring: '<source name>'] ` prefix (R08 — every line of this backend carries it)                                                                                                                                                  | Linux, Windows, macOS                         | pass   |

Notes: the tests run on every platform (the pure modules — `device`, `log`
— are portable; the stub test is `cfg(not(windows))`, the availability test
`cfg(windows)`). The COM-dependent behaviour (the enumeration delivery, the
init sequence, the reconnect path) is **not** driven here — the windows CI
job compiles it; the tone test is the user's manual gate (S-065 §8). The
A/V delay state machine (S-065-R10a) has its own file — see
`obs-audio-monitor-wasapi-delay.md`.
