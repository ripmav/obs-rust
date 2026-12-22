# Test matrix: obs-audio-monitor-pulse playback (P2-15.2)

- Test files: `crates/obs-audio-monitor-pulse/tests/playback.rs`
- Task: P2-15.2
- Golden files: none (expected bytes are the **vector literals** from
  `test/conformance/vectors/utilrest/pulse_monitor_basic.expected`,
  `pulse_monitor_write.expected`, `pulse_monitor_formats.expected` and
  `pulse_monitor_volume.expected` — C reference output, golden)

Spec: S-055 §7.3–§7.5. Crate: `crates/obs-audio-monitor-pulse`. The tests drive
`PulseBackend` against the Rust fake PA server (`tests/common/pafake.rs`, the
mirror of `test/conformance/gen/utilrest_pafake.c`) and pin the same observable
sink writes the C vectors pin — byte-exact, not recomputed.

| Case                                                | Input                                                                    | Expected                                                                                                                                                                                 | Platforms                                  | Status |
| --------------------------------------------------- | ------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------ | ------ |
| `basic_buffers_until_tlength_then_writes`           | f32 48 kHz stereo sink; feed 100 then 1100 frames (planar float, L=0.25) | no write until the buffer reaches tlength 9600 (25 ms), then uncork + one 9600-byte write (`0000803e 000080be` …)                                                                        | Linux (Windows/macOS skip — backend stubs) | pass   |
| `write_single_chunk_by_default`                     | feed tlength frames in one packet                                        | one `pa_stream_write` of the whole buffer (pa offers the full length)                                                                                                                    | Linux (skip elsewhere)                     | pass   |
| `write_chunked_by_pa_offer`                         | begin_write offers a partial buffer                                      | the crate drains only what pa offered, then loops — chunked writes, no overrun                                                                                                           | Linux (skip elsewhere)                     | pass   |
| `write_cancelled_when_pa_offers_more_than_buffered` | begin_write offers more than the buffered bytes                          | the crate cancels the write (pa offered past the buffer)                                                                                                                                 | Linux (skip elsewhere)                     | pass   |
| `write_retries_after_failed_begin`                  | begin_write returns -1 once                                              | the write is retried after the failed begin (no data loss, no spin)                                                                                                                      | Linux (skip elsewhere)                     | pass   |
| `write_grows_buffer_past_two_tlengths`              | feed more than 2×tlength without draining                                | the buffer grows; the >2×tlength path is exercised (C grows the buffer)                                                                                                                  | Linux (skip elsewhere)                     | pass   |
| `write_skipped_without_active_refs`                 | `activate_refs = 0`                                                      | no write (the playback callback is skipped without active refs)                                                                                                                          | Linux (skip elsewhere)                     | pass   |
| `formats_native_targets_exact_bytes`                | u8 / s16 / s32 / f32 100 Hz stereo sinks; 4 frames L=0.125 step 0.125    | byte-exact writes: u8 `8f709f60af50bf40`, s16 `ff0f01f0ff1f01e0ff2f01d0ff3f01c0`, s32/f32 24-byte prefixes + 0.5 tails; tlength 4/16/16/16                                               | Linux (skip elsewhere)                     | pass   |
| `formats_unsupported_fall_back_to_float32`          | s24 and a-law sinks                                                      | OBS requests float32 instead + logs `Sample format …not supported by OBS,using float32le instead for recording` (Q-6 text)                                                               | Linux (skip elsewhere)                     | pass   |
| `formats_channel_counts_and_fallback`               | mono / 4.0 / 4.1 / 5.1 / 6.1 / 7.1 sinks (create + destroy, no play)     | channel map per layout (mono map0=0; stereo map3=7 map4=5; 4.0 map3=4; 4.1 map4=4; 5.1/6.1/7.1 map3=7 map4=5), tlength 16/20/24/32, 7.1 → stereo fallback, `Got 0 packets with 0 frames` | Linux (skip elsewhere)                     | pass   |
| `volume_scaling_exact_bytes`                        | mono sinks, user volume 0.5, 4 frames L=0.125 step 0.125                 | byte-exact: u8 `878f979f`, s16 `ff07ff0fff17ff1f`, s32 `00000008000000100000001800000020`, f32 `0000803d0000003e0000403e0000803e`                                                        | Linux (skip elsewhere)                     | pass   |
| `volume_gate_skips_and_gain_wraps`                  | volume 0 / 1.0 / 2.0 paths                                               | vol 0 → u8 silence `80808080`; the close-to-1.0 gate (within 1e-4) skips scaling; gain wraps through the int truncation                                                                  | Linux (skip elsewhere)                     | pass   |

Notes: the expected bytes are copied from the C vectors (the fake resampler's
float→format conversion + `process_volume`), so these tests pin the same
observable sink writes the C oracle pins — verified by running the 9
`pulse_*` vectors through the C runner (`run.sh check utilrest`: 9/9 ok; the
full check aborts earlier on the pre-existing `pipe_read` glibc/`pclose` sign
discrepancy, unrelated to this crate). The resampler is a seam (a fake factory
mirrors `utilrest_stubs.c`); its numerics are out of scope (S-055 §12). The
tests are `#![cfg(target_os = "linux")]` — the pulse backend stubs
(`available() == false`) on the other OSes.
