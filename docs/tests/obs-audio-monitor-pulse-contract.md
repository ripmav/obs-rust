# Test matrix: obs-audio-monitor-pulse contract (P2-15.2)

- Test files: `crates/obs-audio-monitor-pulse/tests/contract.rs`,
  `crates/obs-audio-monitor-pulse/src/output.rs` (inline `#[cfg(test)]`),
  `crates/obs-audio-monitor-pulse/src/ffi.rs` (inline `#[cfg(test)]`)
- Task: P2-15.2
- Golden files: none (expected values are the **vector literals** from
  `test/conformance/vectors/utilrest/pulse_monitor_errors.expected`,
  `pulse_monitor_lifecycle.expected`, `pulse_monitor_refcount_defect.expected`,
  `pulse_default_match.expected` and `pulse_enum.expected` — C reference output)

Spec: S-055 §7.1–§7.2, §8. Crate: `crates/obs-audio-monitor-pulse`. The
contract tests drive `PulseBackend` against the Rust fake PA server
(`tests/common/pafake.rs`) and pin the C contract's lifecycle / error /
matching behaviour; where a vector pins **defective** C behaviour (D-2), the
test pins the **required** behaviour the spec mandates instead. The src
inline tests cover the pure helpers (the real-libpulse ports + the channel /
format / volume maps).

## `tests/contract.rs` (integration, fake PA server)

| Case                                                      | Input                                                                                                           | Expected                                                                                                                                          | Platforms              | Status |
| --------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------- | ------ |
| `available_is_true`                                       | `PulseBackend::is_available()`                                                                                  | `true` (C `pulseaudio-monitoring-available.c`, S-055 R35)                                                                                         | Linux (skip elsewhere) | pass   |
| `create_failure_paths`                                    | unknown sink / invalid spec / server fail / resampler fail / stream_new fail / connect fail / context not ready | each path logs the C error text, returns `None`, registers nothing, leaves the wrapper stats balanced (D-2)                                       | Linux (skip elsewhere) | pass   |
| `default_id_resolution`                                   | monitoring device `"default"`, default sink `alsa_output.a`                                                     | resolves through the default sink name → `Started Monitoring in 'alsa_output.a'` (the NULL/"" → "" resolution is pinned by `devices_match_cases`) | Linux (skip elsewhere) | pass   |
| `destroy_null_is_a_noop`                                  | `PulseBackend::destroy(None)`                                                                                   | no panic, no state change (C's `if (monitor)` guard)                                                                                              | Linux (skip elsewhere) | pass   |
| `devices_match_cases`                                     | the 14 `pa_match` cases incl. missing default                                                                   | `.monitor` suffix matching, `default` → `<sink>.monitor`, NULL/"" default → `""` resolution                                                       | Linux (skip elsewhere) | pass   |
| `enum_devices_order_and_stop`                             | enum over 3 sinks; callback returns false mid-way                                                               | sinks delivered in server order as `(description, name)`; a false return stops delivery (the query still completes)                               | Linux (skip elsewhere) | pass   |
| `enum_unreachable_server_and_failed_ops`                  | unreachable server / failed operations                                                                          | delivers nothing (a failed init/query delivers no sinks)                                                                                          | Linux (skip elsewhere) | pass   |
| `failed_reset_leaves_monitor_inert_and_safe_to_destroy`   | reset to an unknown sink (init fails)                                                                           | D-3: the monitor is inert (no stream, no resampler) + safe to destroy; the registry entry survives until destroy                                  | Linux (skip elsewhere) | pass   |
| `feedback_loop_default_setting_resolved`                  | ignore mode, setting `"default"`                                                                                | the default setting resolves + ignore mode engages (no capture callback)                                                                          | Linux (skip elsewhere) | pass   |
| `feedback_loop_ignore_mode`                               | `do_not_self_monitor` + a matching `*.monitor` setting                                                          | ignore mode: no capture callback added (feedback prevention)                                                                                      | Linux (skip elsewhere) | pass   |
| `feedback_loop_non_matching_or_no_flag_is_a_real_monitor` | non-matching setting / no `do_not_self_monitor` flag                                                            | a real monitor: the capture callback is added                                                                                                     | Linux (skip elsewhere) | pass   |
| `refcount_defect_fixed`                                   | a failed create (no monitoring device), then a working create + enum                                            | D-2: the failed create leaves the refcount/registry untouched; later monitoring + enumeration work                                                | Linux (skip elsewhere) | pass   |
| `reset_restarts_on_new_device`                            | create on `alsa_output.a`, reset to `alsa_output.b` (s16)                                                       | the old stream is stopped + the new device monitored; playback on the reset monitor writes (s16 bytes); the registry id survives the reset        | Linux (skip elsewhere) | pass   |

## src inline unit tests (pure helpers)

| Case                                              | File        | Input                                    | Expected                                                                                                                     | Platforms              | Status |
| ------------------------------------------------- | ----------- | ---------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------- | ---------------------- | ------ |
| `usec_to_bytes_truncates_the_frame_count_first`   | `ffi.rs`    | `pa_usec_to_bytes` on u8 100 Hz stereo   | the real libpulse truncates the frame count before multiplying (100 Hz → 4 bytes, not 5)                                     | Linux (skip elsewhere) | pass   |
| `frame_size_and_validity`                         | `ffi.rs`    | `pa_frame_size` / `pa_sample_spec_valid` | the real libpulse frame sizes + validity (invalid spec → the C assert path)                                                  | Linux (skip elsewhere) | pass   |
| `format_names`                                    | `ffi.rs`    | `pa_sample_format_to_string`             | `u8` / `s16le` / `float32le` / `s32le` / `s24le` / `aLaw` (Q-6 log text)                                                     | Linux (skip elsewhere) | pass   |
| `channel_map_per_layout`                          | `output.rs` | `channel_map` per speaker layout         | the C channel map per layout (map0/map3/map4 per §7.5)                                                                       | Linux (skip elsewhere) | pass   |
| `channels_to_obs_speakers_mapping`                | `output.rs` | `channels_to_obs_speakers`               | the C channel-count → OBS speaker mapping                                                                                    | Linux (skip elsewhere) | pass   |
| `to_obs_audio_format_mapping`                     | `output.rs` | `to_obs_audio_format`                    | the C PA format → OBS audio_format mapping (unsupported → float32)                                                           | Linux (skip elsewhere) | pass   |
| `volume_gate_is_close_float`                      | `output.rs` | `scales_volume` at the 1e-4 boundary     | the close-to-1.0 gate (0.9999 scales — the f32 difference exceeds 1e-4; the boundary is not a vector case)                   | Linux (skip elsewhere) | pass   |
| `process_volume_u8_scales_around_midpoint`        | `output.rs` | `process_volume` u8                      | scales around the 128 midpoint (`(x-128)*vol+128`)                                                                           | Linux (skip elsewhere) | pass   |
| `process_volume_int_formats_truncate_toward_zero` | `output.rs` | `process_volume` s16                     | int truncation toward zero (s16/s32)                                                                                         | Linux (skip elsewhere) | pass   |
| `process_volume_other_formats_untouched`          | `output.rs` | `process_volume` float32 / other         | float32 scales; other formats untouched                                                                                      | Linux (skip elsewhere) | pass   |
| `free_routine_clears_owned_state`                 | `output.rs` | `monitor_free` on an initialised monitor | D-2/D-3: free clears all owned state (stream, resampler, pending); a monitor after a failed reset is inert + safe to destroy | Linux (skip elsewhere) | pass   |

Notes: the tests are `#![cfg(target_os = "linux")]` — the pulse backend stubs
(`available() == false`) on Windows/macOS, so the whole suite is Linux-only (the
obs-util `tests/os_time.rs` precedent). The resampler is a seam (a fake factory
mirrors `utilrest_stubs.c`); its numerics are out of scope (S-055 §12). The
`MonitorBackend::create`/`reset` trait forwarders return `None`/no-op until the
engine port (P4-05) supplies the real source type — the source-driven lifecycle
is the inherent `PulseBackend::create`/`reset`/`destroy` (the monitor is
heap-allocated so the source's capture-callback back-pointer stays valid across
moves, matching C's `bmemdup`).
