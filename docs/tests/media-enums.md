# Test matrix: obs-media-io enums (P2-01.1)

- Test file / issue: `crates/obs-media-io/src/enums.rs` (inline `#[cfg(test)] mod tests`)
- Task: P2-01.1
- Golden files: none (the numeric goldens are the conformance vectors
  `test/conformance/vectors/mediaconv/01-enums-layouts.expected`, cross-checked
  by `tests/enums_header.rs` and `examples/mediaconv_dump.rs`)

Spec: S-013 §3.1, R01. Crate: `crates/obs-media-io`, module `enums`.

| Case                        | Input                                                                                                                                                                | Expected                                                                                                                                                                                              | Platforms             | Status |
| --------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------- | ------ |
| `tables_round_trip`         | every entry of the 7 C-name tables (`VIDEO_FORMAT_ENUMS` … `SPEAKER_LAYOUT_ENUMS`)                                                                                   | `TryFrom<i32>(variant as i32)` round-trips to the same variant                                                                                                                                        | Linux, Windows, macOS | pass   |
| `pitfall_values`            | `SPEAKERS_7POINT1`, value 7, value 9, `VIDEO_FORMAT_R10L`, value 26, value −1                                                                                        | 7POINT1 = 8 (no 7), 7/9 invalid; R10L = 25 (last), 26/−1 invalid; 26 video formats                                                                                                                    | Linux, Windows, macOS | pass   |
| `constants`                 | `MAX_AV_PLANES`, `MAX_AUDIO_MIXES`, `MAX_AUDIO_CHANNELS`, `MAX_DEVICE_INPUT_CHANNELS`, `AUDIO_OUTPUT_FRAMES`, `TOTAL_AUDIO_SIZE`, `VIDEO_OUTPUT_*`, `AUDIO_OUTPUT_*` | 8, 6, 8, 64, 1024, 196608 (= 6·8·1024·4), 0/−1/−2                                                                                                                                                     | Linux, Windows, macOS | pass   |
| layout `const _` assertions | `size_of`/`offset_of` of the 7 enums and the `#[repr(C)]` mirrors (`VideoData`, `AudioData`, `AudioOutputData`, `VideoScaleInfo`, `AudioConvertInfo`)                | enums 4 bytes (LP64 `int`); video_data 104 (0/64/96), audio_data 80 (0/64/72), audio_output_data 64, video_scale_info 20 (0/4/8/12/16), audio_convert_info 16 (0/4/8/12) — compile-time, any platform | Linux, Windows, macOS | pass   |

Notes: the `video_frame` layout mirror landed with P2-03.3
(`src/frame.rs`, asserted against the vector-01 lines — matrix
`media-frame.md`); `media_frames_per_second` belongs to the frame-rate port
and is deliberately absent. Numeric values against the pinned headers:
`tests/enums_header.rs`; mediaconv dump diff:
`examples/mediaconv_dump.rs` (01-enums-layouts section byte-identical apart
from the two later-subtask structs).
